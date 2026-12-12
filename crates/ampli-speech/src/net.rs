//! Whisper's network, after OpenAI's `model.py` and candle's port of it, with one change:
//! the decoder keeps what it worked out for earlier tokens ([`State`]), so each new token
//! costs one step instead of a pass over every token before it. candle's own decoder
//! caches only its view of the audio, which made a long prompt slow.

use candle_core::{D, Device, IndexOp, Result, Tensor};
use candle_nn::{Conv1d, Conv1dConfig, Embedding, LayerNorm, Linear, Module, VarBuilder};
use candle_transformers::models::whisper::Config;

fn layer_norm(size: usize, vb: VarBuilder) -> Result<LayerNorm> {
    Ok(LayerNorm::new(
        vb.get(size, "weight")?,
        vb.get(size, "bias")?,
        1e-5,
    ))
}

fn conv1d(input: usize, output: usize, stride: usize, vb: VarBuilder) -> Result<Conv1d> {
    let config = Conv1dConfig {
        padding: 1,
        stride,
        ..Default::default()
    };
    Ok(Conv1d::new(
        vb.get((output, input, 3), "weight")?,
        Some(vb.get(output, "bias")?),
        config,
    ))
}

/// The encoder's fixed position signal.
fn sinusoids(length: usize, channels: usize, device: &Device) -> Result<Tensor> {
    let increment = 10_000f32.ln() / (channels / 2 - 1) as f32;
    let inv: Vec<f32> = (0..channels / 2)
        .map(|i| (i as f32 * -increment).exp())
        .collect();
    let inv = Tensor::new(inv.as_slice(), device)?.unsqueeze(0)?;
    let time = Tensor::arange(0, length as u32, device)?
        .to_dtype(candle_core::DType::F32)?
        .unsqueeze(1)?;
    let scaled = time.broadcast_mul(&inv)?;
    Tensor::cat(&[scaled.sin()?, scaled.cos()?], 1)
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    heads: usize,
}

impl Attention {
    fn load(n: usize, heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Attention {
            query: candle_nn::linear(n, n, vb.pp("q_proj"))?,
            key: candle_nn::linear_no_bias(n, n, vb.pp("k_proj"))?,
            value: candle_nn::linear(n, n, vb.pp("v_proj"))?,
            out: candle_nn::linear(n, n, vb.pp("out_proj"))?,
            heads,
        })
    }

    /// `(1, len, n)` to `(1, heads, len, n / heads)`.
    fn split(&self, x: &Tensor) -> Result<Tensor> {
        let (b, len, n) = x.dims3()?;
        x.reshape((b, len, self.heads, n / self.heads))?
            .transpose(1, 2)?
            .contiguous()
    }

    /// Keys and values for `x`, split into heads.
    fn keys_values(&self, x: &Tensor) -> Result<(Tensor, Tensor)> {
        Ok((
            self.split(&self.key.forward(x)?)?,
            self.split(&self.value.forward(x)?)?,
        ))
    }

    /// Attends from `x` to the given keys and values.
    fn attend(&self, x: &Tensor, k: &Tensor, v: &Tensor, mask: Option<&Tensor>) -> Result<Tensor> {
        let q = self.split(&self.query.forward(x)?)?;
        let scale = ((q.dim(D::Minus1)?) as f64).powf(-0.5);
        let mut w = (q * scale)?.matmul(&k.t()?)?;
        if let Some(mask) = mask {
            w = w.broadcast_add(mask)?;
        }
        let w = candle_nn::ops::softmax_last_dim(&w)?;
        let y = w.matmul(v)?.transpose(1, 2)?.flatten_from(2)?;
        self.out.forward(&y)
    }
}

struct Block {
    attn: Attention,
    attn_ln: LayerNorm,
    /// The decoder's attention to the audio.
    cross: Option<(Attention, LayerNorm)>,
    fc1: Linear,
    fc2: Linear,
    mlp_ln: LayerNorm,
}

impl Block {
    fn load(n: usize, heads: usize, cross: bool, vb: VarBuilder) -> Result<Self> {
        let cross = if cross {
            Some((
                Attention::load(n, heads, vb.pp("encoder_attn"))?,
                layer_norm(n, vb.pp("encoder_attn_layer_norm"))?,
            ))
        } else {
            None
        };
        Ok(Block {
            attn: Attention::load(n, heads, vb.pp("self_attn"))?,
            attn_ln: layer_norm(n, vb.pp("self_attn_layer_norm"))?,
            cross,
            fc1: candle_nn::linear(n, n * 4, vb.pp("fc1"))?,
            fc2: candle_nn::linear(n * 4, n, vb.pp("fc2"))?,
            mlp_ln: layer_norm(n, vb.pp("final_layer_norm"))?,
        })
    }

    fn mlp(&self, x: &Tensor) -> Result<Tensor> {
        let y = self
            .fc2
            .forward(&self.fc1.forward(&self.mlp_ln.forward(x)?)?.gelu()?)?;
        x + y
    }
}

pub(crate) struct Encoder {
    conv1: Conv1d,
    conv2: Conv1d,
    positions: Tensor,
    blocks: Vec<Block>,
    ln: LayerNorm,
}

impl Encoder {
    pub(crate) fn load(vb: VarBuilder, c: &Config) -> Result<Self> {
        let n = c.d_model;
        Ok(Encoder {
            conv1: conv1d(c.num_mel_bins, n, 1, vb.pp("conv1"))?,
            conv2: conv1d(n, n, 2, vb.pp("conv2"))?,
            positions: sinusoids(c.max_source_positions, n, vb.device())?,
            blocks: (0..c.encoder_layers)
                .map(|i| {
                    Block::load(
                        n,
                        c.encoder_attention_heads,
                        false,
                        vb.pp(format!("layers.{i}")),
                    )
                })
                .collect::<Result<_>>()?,
            ln: layer_norm(n, vb.pp("layer_norm"))?,
        })
    }

    /// Mel spectrogram `(1, bins, frames)` to audio features `(1, frames / 2, n)`.
    pub(crate) fn forward(&self, mel: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(mel)?.gelu()?;
        let x = self.conv2.forward(&x)?.gelu()?.transpose(1, 2)?;
        let len = x.dim(1)?;
        let mut x = x.broadcast_add(&self.positions.narrow(0, 0, len)?)?;
        for block in &self.blocks {
            let h = block.attn_ln.forward(&x)?;
            let (k, v) = block.attn.keys_values(&h)?;
            x = (&x + block.attn.attend(&h, &k, &v, None)?)?;
            x = block.mlp(&x)?;
        }
        self.ln.forward(&x)
    }
}

pub(crate) struct Decoder {
    embedding: Embedding,
    positions: Tensor,
    blocks: Vec<Block>,
    ln: LayerNorm,
}

/// The decoder part-way through one window: the audio's keys and values for each block,
/// and the keys and values of the tokens fed so far. Cloning it is cheap (the tensors are
/// shared).
#[derive(Clone)]
pub(crate) struct State {
    audio: Vec<(Tensor, Tensor)>,
    tokens: Vec<Option<(Tensor, Tensor)>>,
    len: usize,
}

impl State {
    /// How many tokens have been fed.
    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

impl Decoder {
    pub(crate) fn load(vb: VarBuilder, c: &Config) -> Result<Self> {
        let n = c.d_model;
        Ok(Decoder {
            embedding: candle_nn::embedding(c.vocab_size, n, vb.pp("embed_tokens"))?,
            positions: vb.get((c.max_target_positions, n), "embed_positions.weight")?,
            blocks: (0..c.decoder_layers)
                .map(|i| {
                    Block::load(
                        n,
                        c.decoder_attention_heads,
                        true,
                        vb.pp(format!("layers.{i}")),
                    )
                })
                .collect::<Result<_>>()?,
            ln: layer_norm(n, vb.pp("layer_norm"))?,
        })
    }

    /// A fresh state for the audio `features` from [`Encoder::forward`].
    pub(crate) fn start(&self, features: &Tensor) -> Result<State> {
        let audio = self
            .blocks
            .iter()
            .map(|b| match &b.cross {
                Some((attn, _)) => attn.keys_values(features),
                None => Err(candle_core::Error::Msg(
                    "decoder block without audio".into(),
                )),
            })
            .collect::<Result<_>>()?;
        Ok(State {
            audio,
            tokens: vec![None; self.blocks.len()],
            len: 0,
        })
    }

    /// Feeds `tokens` after those already in `state`, and gives the decoder's scores at the
    /// last `rows` of them `(rows, vocabulary)`: each row predicts the token after its own.
    pub(crate) fn forward(&self, state: &mut State, tokens: &[u32], rows: usize) -> Result<Tensor> {
        let device = self.positions.device();
        let (past, count) = (state.len, tokens.len());
        let input = Tensor::new(tokens, device)?.unsqueeze(0)?;
        let mut x = self
            .embedding
            .forward(&input)?
            .broadcast_add(&self.positions.narrow(0, past, count)?)?;
        // Each new token sees those before it, not those after.
        let mask = if count > 1 {
            let mask: Vec<f32> = (0..count)
                .flat_map(|i| {
                    (0..past + count)
                        .map(move |j| if j > past + i { f32::NEG_INFINITY } else { 0.0 })
                })
                .collect();
            Some(Tensor::from_vec(mask, (count, past + count), device)?)
        } else {
            None
        };
        for (i, block) in self.blocks.iter().enumerate() {
            let h = block.attn_ln.forward(&x)?;
            let (k, v) = block.attn.keys_values(&h)?;
            let (k, v) = match &state.tokens[i] {
                Some((pk, pv)) => (Tensor::cat(&[pk, &k], 2)?, Tensor::cat(&[pv, &v], 2)?),
                None => (k, v),
            };
            x = (&x + block.attn.attend(&h, &k, &v, mask.as_ref())?)?;
            state.tokens[i] = Some((k, v));
            if let Some((attn, ln)) = &block.cross {
                let (ak, av) = &state.audio[i];
                x = (&x + attn.attend(&ln.forward(&x)?, ak, av, None)?)?;
            }
            x = block.mlp(&x)?;
        }
        state.len += count;
        let rows = rows.min(count);
        let x = self.ln.forward(&x.narrow(1, count - rows, rows)?)?.i(0)?;
        x.matmul(&self.embedding.embeddings().t()?)
    }
}

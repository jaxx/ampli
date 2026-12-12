//! Whisper's tokens: ids of the special tokens, and text from the GPT-2 style byte-level
//! vocabulary in the model's `tokenizer.json`.

use std::collections::HashMap;

use crate::SpeechError;

#[derive(Debug)]
pub struct Vocab {
    /// Token text in the byte-level alphabet, by id.
    text: HashMap<u32, String>,
    ids: HashMap<String, u32>,
    /// The byte each character of the byte-level alphabet stands for.
    bytes: HashMap<char, u8>,
}

impl Vocab {
    pub fn parse(json: &[u8]) -> Result<Vocab, SpeechError> {
        let bad = |what: &str| SpeechError::Model(format!("tokenizer.json: {what}"));
        let json: serde_json::Value =
            serde_json::from_slice(json).map_err(|e| bad(&e.to_string()))?;
        let mut ids = HashMap::new();
        let vocab = json["model"]["vocab"]
            .as_object()
            .ok_or_else(|| bad("no vocab"))?;
        for (token, id) in vocab {
            ids.insert(
                token.clone(),
                id.as_u64().ok_or_else(|| bad("bad id"))? as u32,
            );
        }
        for added in json["added_tokens"].as_array().into_iter().flatten() {
            if let (Some(token), Some(id)) = (added["content"].as_str(), added["id"].as_u64()) {
                ids.insert(token.to_owned(), id as u32);
            }
        }
        let text = ids.iter().map(|(t, &id)| (id, t.clone())).collect();
        Ok(Vocab {
            text,
            ids,
            bytes: byte_alphabet(),
        })
    }

    pub fn id(&self, token: &str) -> Result<u32, SpeechError> {
        self.ids
            .get(token)
            .copied()
            .ok_or_else(|| SpeechError::Model(format!("no token {token}")))
    }

    /// The language a language token such as `<|en|>` names.
    pub fn language(&self, id: u32) -> Option<&str> {
        let token = self.text.get(&id)?;
        let code = token.strip_prefix("<|")?.strip_suffix("|>")?;
        (2..=3).contains(&code.len()).then_some(code)
    }

    /// The text of text tokens (special tokens are skipped).
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::new();
        for token in ids.iter().filter_map(|id| self.text.get(id)) {
            if token.starts_with("<|") {
                continue;
            }
            bytes.extend(token.chars().filter_map(|c| self.bytes.get(&c)));
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// GPT-2's byte-level alphabet: printable bytes stand for themselves, the others for the
/// characters from U+0100 on, in order.
fn byte_alphabet() -> HashMap<char, u8> {
    let mut next = 0x100;
    (0..=255u8)
        .map(|b| {
            let printable = matches!(b, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF);
            let c = if printable {
                u32::from(b)
            } else {
                next += 1;
                next - 1
            };
            (char::from_u32(c).unwrap_or('\0'), b)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_level_tokens_decode_to_utf8() {
        // "Ġ" is the space, "Ã¤" the two bytes of "ä".
        let json = r#"{"model":{"vocab":{"Hello":0,"Ġw":1,"Ã¤":2,"rld":3}},
            "added_tokens":[{"id":50257,"content":"<|endoftext|>"},{"id":50259,"content":"<|en|>"},
            {"id":50307,"content":"<|et|>"}]}"#;
        let vocab = Vocab::parse(json.as_bytes()).unwrap();
        assert_eq!(vocab.decode(&[0, 1, 2, 3, 50257]), "Hello wärld");
        assert_eq!(vocab.id("<|et|>").unwrap(), 50307);
        assert_eq!(vocab.language(50259), Some("en"));
        assert_eq!(vocab.language(50257), None);
        assert!(vocab.id("<|xx|>").is_err());
    }
}

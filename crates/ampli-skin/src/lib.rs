//! Classic `.wsz` skins for ampli: loading, the sprite table and the built-in default skin.
//!
//! A skin is a set of bitmaps ("sheets") plus a few text files. Anything a skin lacks or that
//! fails to decode falls back to ampli's built-in skin, so a [`Skin`] is always complete.

mod bitmap;
mod config;
mod default_skin;
mod font;
mod icon;
mod list_font;
mod skin;
pub mod sprites;

pub use bitmap::{Bitmap, Rect, mix, rgb};
pub use config::{PlaylistStyle, Polygon, Regions, VisColors};
pub use icon::app_icon;
pub use list_font::{LIST_FONT_HEIGHT, draw_list_text, ellipsize, list_text_width};
pub use skin::{Skin, SkinError};
pub use sprites::{Sheet, Sprite};

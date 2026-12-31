//! Attachments belong to the TUI host. Only inline bytes cross ACP.
use agent_client_protocol::v1::schema::ContentBlock;
use agent_client_protocol::v1::schema::ImageContent;
use agent_client_protocol::v1::schema::TextContent;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr;
use color_eyre::eyre::bail;
use color_eyre::eyre::ensure;
use galaxy_code_protocol::user_input::UserInput;
use galaxy_code_utils_image::attachment::MAX_BYTES;
use galaxy_code_utils_image::attachment::{self};
use std::io::Read;
use std::path::Path;

pub(super) fn prompt(items: &mut [UserInput], images_supported: bool) -> Result<Vec<ContentBlock>> {
    let mut blocks = Vec::new();
    for input in items {
        let image = match input {
            UserInput::Text { text, .. } => {
                blocks.push(ContentBlock::Text(TextContent::new(text.clone())));
                continue;
            }
            // Mentions already appear in the user's prompt text.
            UserInput::Mention { .. } | UserInput::Skill { .. } => continue,
            UserInput::Image { .. } | UserInput::LocalImage { .. } if !images_supported => {
                bail!("Session server does not accept image prompts");
            }
            UserInput::LocalImage { path } => {
                let metadata = std::fs::metadata(&*path)
                    .wrap_err_with(|| format!("Cannot inspect {}", path.display()))?;
                ensure!(metadata.is_file(), "Expected a regular image file");
                let file = std::fs::File::open(&*path)
                    .wrap_err_with(|| format!("Cannot open {}", path.display()))?;
                let mut bytes = Vec::new();
                file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
                attachment::encode(path, bytes)?
            }
            UserInput::Image { image_url } => {
                let Some((header, data)) = image_url.split_once(";base64,") else {
                    bail!("Expected an inline base64 image");
                };
                ensure!(
                    header.starts_with("data:image/"),
                    "Expected an image data URL"
                );
                ensure!(
                    data.len() <= MAX_BYTES.div_ceil(3) * 4,
                    "Image exceeds 10 MiB"
                );
                attachment::encode(Path::new("attachment"), STANDARD.decode(data)?)?
            }
            _ => {
                bail!("Unsupported prompt input");
            }
        };
        let data = STANDARD.encode(image.bytes);
        // Keep the same bytes in local replay even if the source disappears.
        *input = UserInput::Image {
            image_url: format!("data:{};base64,{data}", image.mime),
        };
        blocks.push(ContentBlock::Image(ImageContent::new(data, image.mime)));
    }
    ensure!(!blocks.is_empty(), "A prompt needs text or an image");
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn inline_and_local_images_use_the_same_bytes_and_mime() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=";
        std::fs::write(&path, STANDARD.decode(data).unwrap()).unwrap();
        let url = format!("data:image/png;base64,{data}");
        let mut items = [
            UserInput::LocalImage { path },
            UserInput::Text {
                text: "compare".into(),
                text_elements: vec![],
            },
            UserInput::Image {
                image_url: url.clone(),
            },
        ];
        let image = ContentBlock::Image(ImageContent::new(data, "image/png"));
        assert_eq!(
            prompt(&mut items, true).unwrap(),
            vec![
                image.clone(),
                ContentBlock::Text(TextContent::new("compare")),
                image
            ]
        );
        assert_eq!(items[0], UserInput::Image { image_url: url });
    }

    #[test]
    fn invalid_or_unsupported_images_fail_the_whole_prompt() {
        for value in [
            "https://example.test/a.png",
            "data:image/png;base64,!!",
            "data:image/png;base64,YQ==",
        ] {
            let mut items = [
                UserInput::Text {
                    text: "describe".into(),
                    text_elements: vec![],
                },
                UserInput::Image {
                    image_url: value.into(),
                },
            ];
            assert!(prompt(&mut items, true).is_err());
            assert!(
                prompt(&mut items, false)
                    .unwrap_err()
                    .to_string()
                    .contains("does not accept image")
            );
        }
    }
}

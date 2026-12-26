//! What the programs that write a document read of a picture: its kind
//! and its size. The picture itself is copied as it is.

/// The kind and the size of a picture.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Picture {
    /// The ending of its file's name: `png` or `jpeg`.
    pub kind: &'static str,
    /// Its width and its height in points of the picture.
    pub width: u32,
    /// The height.
    pub height: u32,
}

fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |n, &b| (n << 8) | u32::from(b))
}

/// What `data` is, if it is a PNG or a JPEG whose size can be read.
pub fn read(data: &[u8]) -> Option<Picture> {
    let picture = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The first part of a PNG says its size.
        if data.get(12..16)? != b"IHDR" {
            return None;
        }
        Picture {
            kind: "png",
            width: number(data.get(16..20)?),
            height: number(data.get(20..24)?),
        }
    } else if data.starts_with(&[0xFF, 0xD8]) {
        // The parts of a JPEG, each with its length, up to the one that
        // begins the picture and says its size.
        let mut at = 2;
        loop {
            while *data.get(at)? == 0xFF && *data.get(at + 1)? == 0xFF {
                at += 1;
            }
            if *data.get(at)? != 0xFF {
                return None;
            }
            let mark = *data.get(at + 1)?;
            at += 2;
            match mark {
                0x01 | 0xD0..=0xD8 => continue,
                0xD9 | 0xDA => return None,
                _ => {}
            }
            let length = number(data.get(at..at + 2)?) as usize;
            if length < 2 {
                return None;
            }
            if matches!(mark, 0xC0..=0xCF) && !matches!(mark, 0xC4 | 0xC8 | 0xCC) {
                break Picture {
                    kind: "jpeg",
                    height: number(data.get(at + 3..at + 5)?),
                    width: number(data.get(at + 5..at + 7)?),
                };
            }
            at = at.checked_add(length)?;
        }
    } else {
        return None;
    };
    (picture.width > 0 && picture.height > 0 && picture.width <= 65_535 && picture.height <= 65_535)
        .then_some(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_a_png_and_of_a_jpeg_is_read() {
        let mut png =
            b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x01\x40\0\0\0\xf0\x08\x02\0\0\0".to_vec();
        assert_eq!(
            read(&png),
            Some(Picture {
                kind: "png",
                width: 320,
                height: 240
            })
        );
        png.truncate(20);
        assert_eq!(read(&png), None);
        // A JPEG: a part of the application, a table, then the picture.
        let jpeg = [
            &[0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xDB, 0, 3, 9][..],
            &[0xFF, 0xFF, 0xC2, 0, 11, 8, 0, 100, 1, 0x2C, 3, 1, 2, 3][..],
        ]
        .concat();
        assert_eq!(
            read(&jpeg),
            Some(Picture {
                kind: "jpeg",
                width: 300,
                height: 100
            })
        );
        for cut in 0..jpeg.len() - 5 {
            assert_eq!(read(&jpeg[..cut]), None, "{cut}");
        }
        assert_eq!(read(b"GIF89a\x01\0\x01\0"), None);
        assert_eq!(read(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(read(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), None);
    }
}

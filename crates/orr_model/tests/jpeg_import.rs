//! JPEG base color images of the common import. The strict import refuses them.
#![cfg(feature = "import")]
#[path = "common/export_fixture.rs"]
mod fixture;

use orr_model::import::{self, common, ImportNote};
use orr_model::{Error, StaticModel};
use serde_json::{json, Value};

const BASELINE: &[u8] = include_bytes!("fixtures/jpeg/baseline.jpg");

type Imported = Result<(StaticModel, Vec<ImportNote>), Error>;

/// The cube of the export fixture with `image` as its external base color.
fn document(mime: Option<&str>) -> (Value, Vec<u8>) {
    let (mut document, bin) = fixture::cube();
    let mut image = json!({"name": "color", "uri": "color.jpg"});
    if let Some(mime) = mime {
        image["mimeType"] = json!(mime);
    }
    document["images"][0] = image;
    (document, bin)
}

fn read(document: &Value, bin: &[u8], image: &[u8]) -> Imported {
    common::import_with_resolver("cube.gltf", &fixture::bytes(document), |uri| match uri {
        "cube.bin" => Ok(bin.to_vec()),
        "color.jpg" => Ok(image.to_vec()),
        other => panic!("unexpected read of {other}"),
    })
}

fn import(image: &[u8]) -> Imported {
    let (document, bin) = document(Some("image/jpeg"));
    read(&document, &bin, image)
}

#[test]
#[cfg(not(feature = "import-jpeg"))]
fn a_build_without_the_decoder_refuses_jpeg() {
    assert!(import(BASELINE).unwrap_err().to_string().contains("only PNG supported"));
}

#[test]
fn the_strict_import_still_refuses_jpeg() {
    let fixture = include_bytes!("fixtures/model.gltf");
    let mut strict: Value = serde_json::from_slice(fixture).unwrap();
    let resolve = |uri: &str| match uri {
        "model.bin" => Ok(include_bytes!("fixtures/model.bin").to_vec()),
        _ => Ok(BASELINE.to_vec()),
    };
    let mut refused = |image: Value| {
        strict["images"][0] = image;
        import::import_with_resolver("model.gltf", &fixture::bytes(&strict), resolve).unwrap_err().to_string()
    };
    assert_eq!(refused(json!({"uri": "a.jpg", "mimeType": "image/jpeg"})), "only PNG supported");
    assert!(refused(json!({"uri": "a.jpg"})).starts_with("PNG: "));
    assert_eq!(refused(json!({"uri": "data:image/jpeg;base64,/9j/"})), "unsupported data URI MIME/encoding");
}

#[cfg(feature = "import-jpeg")]
mod decoded {
    use super::*;
    use base64::Engine;
    use orr_model::import::Item;

    const SUBSAMPLED: &[u8] = include_bytes!("fixtures/jpeg/subsampled.jpg");
    const PROGRESSIVE: &[u8] = include_bytes!("fixtures/jpeg/progressive.jpg");
    const RESTARTS: &[u8] = include_bytes!("fixtures/jpeg/restarts.jpg");
    const GRAY: &[u8] = include_bytes!("fixtures/jpeg/gray.jpg");
    const GRAY_PROGRESSIVE: &[u8] = include_bytes!("fixtures/jpeg/gray_progressive.jpg");
    const ALL: [&[u8]; 6] = [BASELINE, SUBSAMPLED, PROGRESSIVE, RESTARTS, GRAY, GRAY_PROGRESSIVE];
    const COLORS: [[u8; 3]; 4] = [[220, 30, 30], [30, 200, 40], [40, 60, 210], [240, 220, 50]];
    const GRAYS: [[u8; 3]; 4] = [[20; 3], [90; 3], [170; 3], [250; 3]];

    fn assert_quadrants(model: &StaticModel, expected: [[u8; 3]; 4]) {
        let image = &model.source().images[0];
        assert_eq!((image.width, image.height, image.rgba8.len()), (24, 16, 24 * 16 * 4));
        for (i, color) in expected.iter().enumerate() {
            let at = ((4 + 8 * (i / 2)) * 24 + 6 + 12 * (i % 2)) * 4;
            let pixel = &image.rgba8[at..at + 4];
            assert!(pixel.iter().zip(color).all(|(a, b)| a.abs_diff(*b) <= 4), "{i}: {pixel:?} for {color:?}");
            assert_eq!(pixel[3], 255);
        }
    }

    /// `image` with a segment right after the start of image marker.
    fn with_segment(image: &[u8], marker: u8, body: &[u8]) -> Vec<u8> {
        let length = u16::try_from(body.len() + 2).unwrap().to_be_bytes();
        [&image[..2], &[0xff, marker], &length, body, &image[2..]].concat()
    }

    fn with_frame_byte(image: &[u8], offset: usize, value: u8) -> Vec<u8> {
        let frame = image.windows(2).position(|w| w[0] == 0xff && matches!(w[1], 0xc0 | 0xc2)).unwrap();
        let mut image = image.to_vec();
        image[frame + offset] = value;
        image
    }

    #[test]
    fn color_and_grayscale_decode_to_their_colors() {
        for image in [BASELINE, SUBSAMPLED, PROGRESSIVE, RESTARTS] {
            let (model, notes) = import(image).unwrap();
            assert_quadrants(&model, COLORS);
            assert!(!notes.iter().any(|n| matches!(n, ImportNote::ColorProfileIgnored { .. })));
            assert_eq!(StaticModel::from_bytes(&model.to_bytes().unwrap()).unwrap().source(), model.source());
        }
        for image in [GRAY, GRAY_PROGRESSIVE] {
            assert_quadrants(&import(image).unwrap().0, GRAYS);
        }
    }

    #[test]
    fn grayscale_with_an_adobe_marker_decodes() {
        let marked = with_segment(GRAY, 0xee, b"Adobe\0\x64\0\0\0\0\0");
        assert_quadrants(&import(&marked).unwrap().0, GRAYS);
    }

    #[test]
    fn a_uri_without_mime_type_a_data_uri_and_a_buffer_view_work() {
        let (mut by_uri, mut bin) = document(None);
        assert_quadrants(&read(&by_uri, &bin, BASELINE).unwrap().0, COLORS);

        let data = base64::engine::general_purpose::STANDARD.encode(BASELINE);
        by_uri["images"][0]["uri"] = json!(format!("data:image/jpeg;base64,{data}"));
        assert_quadrants(&read(&by_uri, &bin, &[]).unwrap().0, COLORS);

        let view = by_uri["bufferViews"].as_array().unwrap().len();
        let views = by_uri["bufferViews"].as_array_mut().unwrap();
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": BASELINE.len()}));
        bin.extend_from_slice(BASELINE);
        by_uri["buffers"][0]["byteLength"] = json!(bin.len());
        by_uri["images"][0] = json!({"bufferView": view, "mimeType": "image/jpeg"});
        assert_quadrants(&read(&by_uri, &bin, &[]).unwrap().0, COLORS);
    }

    #[test]
    fn unsupported_and_mislabeled_images_are_named() {
        let error = |image: &[u8]| import(image).unwrap_err().to_string();
        let named = |image: &[u8], why: &str| {
            let message = error(image);
            assert!(message.starts_with("image 0 \"color\": JPEG: ") && message.contains(why), "{message}");
        };
        named(include_bytes!("fixtures/jpeg/cmyk.jpg"), "CMYK");
        named(include_bytes!("fixtures/jpeg/rgb_stored.jpg"), "RGB-stored");
        // Lossless frame, 12-bit samples, four channels, a too wide image and no width.
        named(&with_frame_byte(BASELINE, 1, 0xc3), "baseline or progressive");
        named(&with_frame_byte(BASELINE, 4, 12), "12-bit");
        named(&with_frame_byte(BASELINE, 9, 4), "4 channels");
        named(&with_frame_byte(BASELINE, 7, 9), "outside 1..=2048");
        named(&with_frame_byte(BASELINE, 8, 0), "outside 1..=2048");
        named(fixture::PNG, "mimeType does not match");

        let (document, bin) = document(Some("image/png"));
        assert!(read(&document, &bin, BASELINE).unwrap_err().to_string().starts_with("PNG: "));
    }

    #[test]
    fn every_truncation_is_an_error() {
        for image in ALL {
            for end in 0..image.len() {
                assert!(import(&image[..end]).is_err(), "{end} of {}", image.len());
            }
        }
    }

    /// The end marker alone does not make a cut file whole. A progressive file
    /// cut inside its first scan is not covered, see the model crate README.
    #[test]
    fn short_scan_data_before_an_end_marker_is_an_error() {
        for image in [BASELINE, RESTARTS, GRAY] {
            let scan = image.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
            for end in scan..image.len() - 3 {
                let cut = [&image[..end], &[0xff, 0xd9]].concat();
                assert!(import(&cut).is_err(), "{end} of {}", image.len());
            }
        }
    }

    #[test]
    fn damaged_images_do_not_panic() {
        for image in ALL {
            for at in 0..image.len() {
                for value in [0x00, 0x01, 0x11, 0x44, 0x7f, 0xc2, 0xd0, 0xd9, 0xda, 0xff] {
                    let mut damaged = image.to_vec();
                    damaged[at] = value;
                    let _ = import(&damaged);
                }
            }
        }
    }

    #[test]
    fn a_turned_or_profiled_image_is_noted_with_its_source_entry() {
        let exif = |orientation: u8| {
            let tiff = [b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0", &[orientation][..], &[0; 6]].concat();
            with_segment(BASELINE, 0xe1, &[b"Exif\0\0", &tiff[..]].concat())
        };
        let turned = |notes: &[ImportNote]| notes.iter().any(|n| matches!(n, ImportNote::ImageOrientationIgnored { .. }));
        assert!(!turned(&import(&exif(1)).unwrap().1));
        let (model, notes) = import(&exif(6)).unwrap();
        assert!(turned(&notes));
        assert_quadrants(&model, COLORS);

        // The ignored image comes first, so the kept one is renumbered inside the importer.
        let (mut document, bin) = document(Some("image/jpeg"));
        document["images"].as_array_mut().unwrap().swap(0, 1);
        document["textures"] = json!([{"source": 1}, {"source": 0}]);
        let profiled = with_segment(BASELINE, 0xe2, b"ICC_PROFILE\0\x01\x01data");
        let (_, notes) = read(&document, &bin, &profiled).unwrap();
        let image = Item { index: 1, name: Some("color".into()) };
        assert!(notes.contains(&ImportNote::ColorProfileIgnored { image }), "{notes:#?}");
    }

    #[test]
    fn the_shape_is_read_without_the_image() {
        let (document, bin) = document(Some("image/jpeg"));
        let result = import::geometry::read_with_resolver("cube.gltf", &fixture::bytes(&document), |uri| match uri {
            "cube.bin" => Ok(bin.clone()),
            other => panic!("unexpected read of {other}"),
        });
        assert_eq!(result.unwrap().primitives[0].positions.len(), 8);
    }
}

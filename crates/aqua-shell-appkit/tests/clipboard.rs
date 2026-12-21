#[cfg(target_os = "macos")]
mod support;

fn main() {
    #[cfg(target_os = "macos")]
    match std::env::var(cases::PEER) {
        Ok(role) => cases::peer(&role),
        Err(_) => support::main(&cases::ALL),
    }
    #[cfg(not(target_os = "macos"))]
    println!("clipboard: skipped; requires macOS");
}

#[cfg(target_os = "macos")]
mod cases {
    use super::support::{self, case, Case};
    use aqua_shell_appkit::services::{
        app_clipboard, Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, PasteboardName,
    };
    use aqua_shell_appkit::testing::pasteboard;
    use image::ImageEncoder;
    use std::path::PathBuf;
    use std::process::Command;

    pub const PEER: &str = "AQUA_PASTEBOARD_PEER";
    const ARGUMENT: &str = "AQUA_PASTEBOARD_PEER_ARGUMENT";

    pub const ALL: [Case; 6] = [
        case("copied_text_is_read_back_by_another_process_and_back", text),
        case(
            "an_image_round_trips_through_another_process_as_straight_rgba",
            image_round_trip,
        ),
        case("a_tiff_only_image_from_another_app_is_readable", tiff_only),
        case(
            "oversized_png_on_pasteboard_is_rejected",
            oversized_png_rejected,
        ),
        case(
            "oversized_tiff_on_pasteboard_is_rejected",
            oversized_tiff_rejected,
        ),
        case(
            "copied_files_paste_as_paths_in_another_process_and_back",
            files,
        ),
    ];

    const TEXT: &str = "pasteboard h\u{e9}llo \u{4e16}\u{754c} \u{1f600}";

    fn system() -> Box<dyn Clipboard> {
        let (clipboard, backend) = app_clipboard();
        assert_eq!(backend, ClipboardBackend::System);
        assert!(
            matches!(PasteboardName::from_environment(), PasteboardName::Named(_)),
            "cargo runs tests on the private test pasteboard"
        );
        clipboard
    }

    fn peer_run(role: &str, argument: &str) -> String {
        let exe = std::env::current_exe().expect("the test binary knows its path");
        let output = Command::new(exe)
            .env(PEER, role)
            .env(ARGUMENT, argument)
            .output()
            .expect("the peer process runs");
        let stdout = String::from_utf8(output.stdout).expect("the peer prints UTF-8");
        assert!(
            output.status.success(),
            "peer {role} failed: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        stdout.trim_end_matches('\n').to_owned()
    }

    fn pixels() -> ClipboardImage {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 1, 200, 100, 50, 77, 10, 20, 30, 0, 255,
            255, 255, 255,
        ];
        ClipboardImage::new(3, 2, rgba).expect("six RGBA pixels")
    }

    fn tiff_source_png() -> Vec<u8> {
        let rgba = [
            255u8, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0, 40, 108, 220, 255,
        ];
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(&rgba, 2, 2, image::ExtendedColorType::Rgba8)
            .expect("the test PNG encodes");
        bytes
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn png_header_only(width: u32, height: u32, bit_depth: u8) -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(17);
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[bit_depth, 6, 0, 0, 0]);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        let idat = b"IDAT\x00";
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(idat);
        png.extend_from_slice(&crc32(idat).to_be_bytes());
        let iend = b"IEND";
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(iend);
        png.extend_from_slice(&crc32(iend).to_be_bytes());
        png
    }

    fn tiff_header_only(width: u32, height: u32, bits_per_sample: u16) -> Vec<u8> {
        const ENTRY_COUNT: u16 = 9;
        let ifd_offset: u32 = 8;
        let bps_offset: u32 = ifd_offset + 2 + u32::from(ENTRY_COUNT) * 12 + 4;
        let strip_offset: u32 = bps_offset + 8;

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&ifd_offset.to_le_bytes());
        tiff.extend_from_slice(&ENTRY_COUNT.to_le_bytes());

        let mut push_entry = |tag: u16, kind: u16, count: u32, value: u32| {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&kind.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        };
        push_entry(256, 4, 1, width);
        push_entry(257, 4, 1, height);
        push_entry(258, 3, 4, bps_offset);
        push_entry(259, 3, 1, 1);
        push_entry(262, 3, 1, 2);
        push_entry(273, 4, 1, strip_offset);
        push_entry(277, 3, 1, 4);
        push_entry(278, 4, 1, height);
        push_entry(279, 4, 1, 1);
        tiff.extend_from_slice(&0u32.to_le_bytes());

        for _ in 0..4 {
            tiff.extend_from_slice(&bits_per_sample.to_le_bytes());
        }
        tiff.push(0);
        tiff
    }

    fn encode(image: &ClipboardImage) -> String {
        format!(
            "{}x{}:{}",
            image.width(),
            image.height(),
            image
                .rgba()
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    fn same_files(printed: &str, expected: &[PathBuf]) -> bool {
        use std::os::unix::fs::MetadataExt;
        let identity = |path: &std::path::Path| {
            let metadata = std::fs::metadata(path).expect("the pasted path exists");
            (metadata.dev(), metadata.ino())
        };
        let printed: Vec<PathBuf> = printed.lines().map(PathBuf::from).collect();
        printed.len() == expected.len()
            && printed
                .iter()
                .zip(expected)
                .all(|(left, right)| identity(left) == identity(right))
    }

    fn joined(paths: &[PathBuf]) -> String {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn peer(role: &str) {
        let argument = std::env::var(ARGUMENT).unwrap_or_default();
        let mut clipboard = system();
        match role {
            "read-text" => println!(
                "{}",
                clipboard
                    .get_text()
                    .expect("text reads")
                    .unwrap_or_default()
            ),
            "write-text" => clipboard.set_text(argument).expect("text writes"),
            "read-image" => match clipboard.get_image().expect("the image reads") {
                Some(image) => println!("{}", encode(&image)),
                None => println!("no image"),
            },
            "write-tiff" => {
                pasteboard::write_tiff_only(&PasteboardName::from_environment(), &tiff_source_png())
            }
            "read-files" => match clipboard.get_files().expect("files read") {
                Some(paths) => println!("{}", joined(&paths)),
                None => println!("no files"),
            },
            "write-files" => clipboard
                .set_files(argument.lines().map(PathBuf::from).collect())
                .expect("files write"),
            other => panic!("no peer role {other}"),
        }
    }

    fn text() {
        if !support::appkit() {
            return;
        }
        let mut clipboard = system();
        clipboard.set_text(TEXT.into()).expect("the text is copied");
        assert_eq!(peer_run("read-text", ""), TEXT);
        peer_run("write-text", "from the peer");
        assert_eq!(
            clipboard.get_text().expect("the text reads"),
            Some("from the peer".into())
        );
        clipboard.clear().expect("the pasteboard clears");
        assert_eq!(peer_run("read-text", ""), "");
    }

    fn image_round_trip() {
        if !support::appkit() {
            return;
        }
        let mut clipboard = system();
        clipboard.set_image(pixels()).expect("the image is copied");
        assert_eq!(
            peer_run("read-image", ""),
            encode(&pixels()),
            "translucent pixels keep their straight colour"
        );
        assert_eq!(
            clipboard.get_text().expect("text reads"),
            None,
            "copying an image replaces the text"
        );
    }

    fn tiff_only() {
        if !support::appkit() {
            return;
        }
        let mut clipboard = system();
        peer_run("write-tiff", "");
        let image = clipboard
            .get_image()
            .expect("the TIFF reads")
            .expect("a TIFF counts as an image");
        let expected = image::load_from_memory(&tiff_source_png())
            .expect("the test PNG decodes")
            .to_rgba8()
            .into_raw();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(image.rgba(), expected.as_slice());
    }

    fn oversized_png_rejected() {
        if !support::appkit() {
            return;
        }
        let name = PasteboardName::from_environment();
        let mut clipboard = system();

        pasteboard::write_raw_png(&name, &png_header_only(8193, 1, 8));
        let wide_err = clipboard
            .get_image()
            .expect_err("oversized PNG width must be rejected");
        assert!(
            matches!(
                wide_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected InvalidImage or Os error for oversized PNG, got {wide_err:?}"
        );

        pasteboard::write_raw_png(&name, &png_header_only(8192, 8192, 16));
        let alloc_err = clipboard
            .get_image()
            .expect_err("16-bit 8192x8192 PNG must be rejected");
        assert!(
            matches!(
                alloc_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected InvalidImage or Os error for 16-bit 8192x8192 PNG, got {alloc_err:?}"
        );
    }

    fn oversized_tiff_rejected() {
        if !support::appkit() {
            return;
        }
        let name = PasteboardName::from_environment();
        let mut clipboard = system();

        pasteboard::write_raw_tiff(&name, &tiff_header_only(8193, 1, 8));
        let wide_err = clipboard
            .get_image()
            .expect_err("oversized TIFF width must be rejected");
        assert!(
            matches!(
                wide_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected InvalidImage or Os error for oversized TIFF, got {wide_err:?}"
        );

        pasteboard::write_raw_tiff(&name, &tiff_header_only(8192, 8192, 16));
        let bpp_err = clipboard
            .get_image()
            .expect_err("16-bit 8192x8192 TIFF must be rejected");
        assert!(
            matches!(
                bpp_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected InvalidImage or Os error for 16-bit 8192x8192 TIFF, got {bpp_err:?}"
        );
    }

    fn files() {
        if !support::appkit() {
            return;
        }
        let root = std::env::temp_dir().join(format!("aqua-pasteboard-{}", std::process::id()));
        std::fs::create_dir_all(root.join("folder")).expect("the temp folder exists");
        std::fs::write(root.join("notes \u{e9}.txt"), "notes").expect("the temp file exists");
        let paths = vec![root.join("notes \u{e9}.txt"), root.join("folder")];
        let mut clipboard = system();
        clipboard
            .set_files(paths.clone())
            .expect("the files are copied");
        let pasted = peer_run("read-files", "");
        assert!(
            same_files(&pasted, &paths),
            "the other process pastes the same files: {pasted:?}"
        );
        let back = vec![root.join("folder")];
        peer_run("write-files", &joined(&back));
        assert_eq!(clipboard.get_files().expect("files read"), Some(back));
        std::fs::remove_dir_all(&root).expect("the temp folder is removed");
    }
}

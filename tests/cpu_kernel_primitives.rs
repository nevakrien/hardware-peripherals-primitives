use hardware_peripherals_primitives::{
    block::SliceDisk,
    fat16::{Error, Fat16},
    flat_program::{Isa, payload},
    scanout::{Mode, PixelFormat, text::TextConsole},
};

fn image(next: u16) -> Vec<u8> {
    let mut disk = vec![0; 8192 * 512];
    let mut word =
        |offset: usize, value: u16| disk[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    word(11, 512);
    word(14, 1);
    word(17, 16);
    word(19, 8192);
    word(22, 32);
    word(510, 0xaa55);
    word(512 + 4, next);
    word(512 + 10, 0xffff);
    disk[13] = 1;
    disk[16] = 1;
    let root = 33 * 512;
    disk[root..root + 11].copy_from_slice(b"HELLO   TXT");
    disk[root + 26] = 2;
    disk[root + 28..root + 32].copy_from_slice(&513u32.to_le_bytes());
    disk[35 * 512 - 1] = b'A';
    disk[37 * 512] = b'B';
    disk
}

#[test]
fn fat_reads_across_fragmented_clusters() {
    let disk = image(5);
    let mut fs = Fat16::mount(SliceDisk::new(&disk, 512).unwrap(), 0).unwrap();
    let entry = fs.lookup(b"/hello.txt").unwrap();
    let mut bytes = [0; 3];
    assert_eq!(fs.read_at(entry, 511, &mut bytes), Ok(2));
    assert_eq!(bytes, *b"AB\0");
    assert_eq!(fs.read_at(entry, 513, &mut bytes), Ok(0));
    assert!(matches!(fs.lookup(b"/missing"), Err(Error::NotFound)));
}

#[test]
fn fat_rejects_bad_links_and_truncated_volumes() {
    let disk = image(0xfff7);
    let mut fs = Fat16::mount(SliceDisk::new(&disk, 512).unwrap(), 0).unwrap();
    let entry = fs.lookup(b"HELLO.TXT").unwrap();
    assert_eq!(fs.read_at(entry, 512, &mut [0]), Err(Error::Corrupt));
    assert!(matches!(
        Fat16::mount(SliceDisk::new(&disk[..512], 512).unwrap(), 0),
        Err(Error::NotFat16)
    ));
}

#[test]
fn fat_rejects_cyclic_and_wrong_length_file_chains_before_copying() {
    for (first_link, second_link, len) in [
        (2u16, 0xffffu16, 513u32), // Self-link.
        (5, 2, 513),               // Two-cluster cycle.
        (0xffff, 0xffff, 513),     // Premature end.
        (5, 0xffff, 512),          // Extra cluster.
    ] {
        let mut disk = image(first_link);
        disk[512 + 10..512 + 12].copy_from_slice(&second_link.to_le_bytes());
        let size = 33 * 512 + 28;
        disk[size..size + 4].copy_from_slice(&len.to_le_bytes());
        let mut fs = Fat16::mount(SliceDisk::new(&disk, 512).unwrap(), 0).unwrap();
        let entry = fs.lookup(b"HELLO.TXT").unwrap();
        let mut out = [0; 1];
        assert_eq!(fs.read_at(entry, 511, &mut out), Err(Error::Corrupt));
        assert_eq!(out, [0]);
    }
}

#[test]
fn flat_image_checks_header_architecture_and_size() {
    let image = b"CPP1\x01\0\0\0abc";
    assert_eq!(payload(image, Isa::X86_64, 3), Ok(&b"abc"[..]));
    assert!(payload(image, Isa::X86_64, 2).is_err());
    assert!(payload(image, Isa::Aarch64, 3).is_err());
    assert!(payload(&image[..8], Isa::X86_64, 3).is_err());
    assert!(payload(b"junk\x01\0\0\0abc", Isa::X86_64, 3).is_err());
}

#[test]
fn text_scrolls_with_stride_and_does_not_touch_padding() {
    let mut pixels = [99; 10 * 16];
    let mode = Mode {
        width: 8,
        height: 16,
        format: PixelFormat::Xrgb8888,
    };
    let mut console = TextConsole::new(&mut pixels, mode, 10, 1, 1, 0).unwrap();
    console.clear();
    console.write_bytes(b"A\nB");
    let second = console.pixels()[80..].to_vec();
    assert!(second.contains(&1));
    console.write_bytes(b"\n");
    assert_eq!(&console.pixels()[..80], second);
    for row in console.pixels().chunks_exact(10) {
        assert_eq!(row[8..], [99, 99]);
    }
}

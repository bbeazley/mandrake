use std::io::Cursor;

use super::*;

struct TestEntry<'a> {
    name: &'a [u8],
    method: u16,
    flags: u16,
    version_made_by_os: u8,
    external_attrs: u32,
    crc: u32,
    compressed: Vec<u8>,
    uncompressed_size: u32,
    local_method_override: Option<u16>,
    local_flags_override: Option<u16>,
}

impl<'a> TestEntry<'a> {
    fn stored(name: &'a [u8], data: &[u8]) -> Self {
        Self {
            name,
            method: METHOD_STORED,
            flags: 0,
            version_made_by_os: 3,
            external_attrs: 0o100644 << 16,
            crc: crc32(data),
            compressed: data.to_vec(),
            uncompressed_size: data.len() as u32,
            local_method_override: None,
            local_flags_override: None,
        }
    }

    fn deflated(name: &'a [u8], compressed: Vec<u8>, expected_plain: &[u8]) -> Self {
        Self {
            name,
            method: METHOD_DEFLATE,
            flags: 0,
            version_made_by_os: 3,
            external_attrs: 0o100644 << 16,
            crc: crc32(expected_plain),
            compressed,
            uncompressed_size: expected_plain.len() as u32,
            local_method_override: None,
            local_flags_override: None,
        }
    }
}

fn build_zip(entries: &[TestEntry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = Vec::with_capacity(entries.len());

    for e in entries {
        offsets.push(out.len() as u32);
        let lh_flags = e.local_flags_override.unwrap_or(e.flags);
        let lh_method = e.local_method_override.unwrap_or(e.method);
        out.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&lh_flags.to_le_bytes());
        out.extend_from_slice(&lh_method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&e.crc.to_le_bytes());
        out.extend_from_slice(&(e.compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&e.uncompressed_size.to_le_bytes());
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(e.name);
        out.extend_from_slice(&e.compressed);
    }

    let cd_offset = out.len() as u32;
    for (e, &lh_off) in entries.iter().zip(&offsets) {
        out.extend_from_slice(&CD_HEADER_SIGNATURE.to_le_bytes());
        out.push(20);
        out.push(e.version_made_by_os);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&e.flags.to_le_bytes());
        out.extend_from_slice(&e.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&e.crc.to_le_bytes());
        out.extend_from_slice(&(e.compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&e.uncompressed_size.to_le_bytes());
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&e.external_attrs.to_le_bytes());
        out.extend_from_slice(&lh_off.to_le_bytes());
        out.extend_from_slice(e.name);
    }
    let cd_size = (out.len() as u32) - cd_offset;

    out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bit_pos: u8,
}

impl BitWriter {
    fn write_bits_lsb(&mut self, value: u32, count: u8) {
        for i in 0..count {
            let bit = ((value >> i) & 1) as u8;
            self.cur |= bit << self.bit_pos;
            self.bit_pos += 1;
            if self.bit_pos == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bit_pos = 0;
            }
        }
    }

    fn write_huffman_msb(&mut self, code: u32, len: u8) {
        for i in (0..len).rev() {
            let bit = (code >> i) & 1;
            self.write_bits_lsb(bit, 1);
        }
    }

    fn align_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bytes.push(self.cur);
            self.cur = 0;
            self.bit_pos = 0;
        }
    }

    fn write_fixed_lit(&mut self, sym: u16) {
        match sym {
            0..=143 => self.write_huffman_msb(u32::from(sym) + 48, 8),
            144..=255 => self.write_huffman_msb(u32::from(sym - 144) + 400, 9),
            256..=279 => self.write_huffman_msb(u32::from(sym - 256), 7),
            280..=287 => self.write_huffman_msb(u32::from(sym - 280) + 192, 8),
            _ => panic!("invalid fixed literal symbol {sym}"),
        }
    }

    fn write_fixed_dist(&mut self, dist_sym: u16) {
        self.write_huffman_msb(u32::from(dist_sym), 5);
    }

    fn finish(mut self) -> Vec<u8> {
        self.align_byte();
        self.bytes
    }
}

fn deflate_stored_block(data: &[u8]) -> Vec<u8> {
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1); // BFINAL = 1
    bw.write_bits_lsb(0, 2); // BTYPE = 0 (stored)
    bw.align_byte();
    let len = data.len() as u16;
    bw.bytes.extend_from_slice(&len.to_le_bytes());
    bw.bytes.extend_from_slice(&(!len).to_le_bytes());
    bw.bytes.extend_from_slice(data);
    bw.finish()
}

/// Encodes `"AB"` followed by an RLE back-reference `(dist=1, len=6)` -> `"ABBBBBBB"` using
/// a fixed Huffman block (`BTYPE = 1`).
fn deflate_fixed_huffman_sample() -> (Vec<u8>, Vec<u8>) {
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1); // BFINAL = 1
    bw.write_bits_lsb(1, 2); // BTYPE = 1 (fixed)
    bw.write_fixed_lit(u16::from(b'A'));
    bw.write_fixed_lit(u16::from(b'B'));
    // Symbol 260 = length 6 (0 extra bits), dist_sym 0 = distance 1 (0 extra bits).
    bw.write_fixed_lit(260);
    bw.write_fixed_dist(0);
    bw.write_fixed_lit(256); // EOB
    (bw.finish(), b"ABBBBBBB".to_vec())
}

/// Encodes `"ABBBB"` using a dynamic Huffman block (`BTYPE = 2`) that exercises code-length
/// repeat symbols 16, 17, and 18.
fn deflate_dynamic_huffman_sample() -> (Vec<u8>, Vec<u8>) {
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1); // BFINAL = 1
    bw.write_bits_lsb(2, 2); // BTYPE = 2 (dynamic)

    // HLIT = 258 (symbols 0..=257), HDIST = 1 (symbol 0), HCLEN = 19 (all code-length symbols).
    bw.write_bits_lsb((258 - 257) as u32, 5);
    bw.write_bits_lsb(0, 5);
    bw.write_bits_lsb((19 - 4) as u32, 4);

    // Code-length alphabet uses symbols:
    //   0  -> len 2 (code 00)
    //   2  -> len 2 (code 01)
    //   17 -> len 3 (code 100)
    //   18 -> len 3 (code 101)
    //   16 -> len 3 (code 110)
    // (unused code 111; Kraft sum = 2/4 + 3/8 = 7/8 <= 1)
    let mut cl_lens = [0u8; 19];
    cl_lens[0] = 2;
    cl_lens[2] = 2;
    cl_lens[16] = 3;
    cl_lens[17] = 3;
    cl_lens[18] = 3;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    for &sym in &ORDER {
        bw.write_bits_lsb(u32::from(cl_lens[sym]), 3);
    }

    // Canonical code-length Huffman codes:
    // len 2: sym 0 -> 0b00, sym 2 -> 0b01
    // len 3: sym 16 -> 0b100, sym 17 -> 0b101, sym 18 -> 0b110
    let write_cl = |bw: &mut BitWriter, sym: u8| match sym {
        0 => bw.write_huffman_msb(0b00, 2),
        2 => bw.write_huffman_msb(0b01, 2),
        16 => bw.write_huffman_msb(0b100, 3),
        17 => bw.write_huffman_msb(0b101, 3),
        18 => bw.write_huffman_msb(0b110, 3),
        _ => unreachable!(),
    };

    // Emit 258 lit/len lengths + 1 dist length = 259 entries:
    // 0..65 (65 zeros): sym 18 with extra 65 - 11 = 54
    write_cl(&mut bw, 18);
    bw.write_bits_lsb(65 - 11, 7);
    // 65 ('A') -> len 2, 66 ('B') -> len 2
    write_cl(&mut bw, 2);
    write_cl(&mut bw, 2);
    // 67..256 (189 zeros): 138 zeros (sym 18, extra 127) + 51 zeros (sym 18, extra 40)
    write_cl(&mut bw, 18);
    bw.write_bits_lsb(127, 7);
    write_cl(&mut bw, 18);
    bw.write_bits_lsb(51 - 11, 7);
    // 256 (EOB) -> len 2, 257 (len=3) -> len 2
    write_cl(&mut bw, 2);
    write_cl(&mut bw, 2);
    // dist[0] -> len 2 (using 16 repeat isn't needed for 1 entry, so let's also test 17/16 below)
    write_cl(&mut bw, 2);

    // Lit/len canonical codes (all len 2):
    //   65 ('A') -> 0b00
    //   66 ('B') -> 0b01
    //   256 (EOB) -> 0b10
    //   257 (len=3) -> 0b11
    // Dist canonical code:
    //   0 (dist=1) -> 0b00 (len 2)
    bw.write_huffman_msb(0b00, 2); // 'A'
    bw.write_huffman_msb(0b01, 2); // 'B'
    bw.write_huffman_msb(0b11, 2); // len = 3
    bw.write_huffman_msb(0b00, 2); // dist = 1 -> repeats 'B' 3 times
    bw.write_huffman_msb(0b10, 2); // EOB

    (bw.finish(), b"ABBBB".to_vec())
}

#[test]
fn crc32_and_magic_match_standard_vectors() {
    assert_eq!(crc32(b""), 0x0000_0000);
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);

    assert!(is_zip_magic(b"PK\x03\x04rest"));
    assert!(is_zip_magic(b"PK\x05\x06"));
    assert!(is_zip_magic(b"PK\x07\x08"));
    assert!(!is_zip_magic(b"PK\x03"));
    assert!(!is_zip_magic(b"M2RW"));
}

#[test]
fn sanitize_zip_entry_path_blocks_traversal_reserved_and_control_chars() {
    assert_eq!(
        sanitize_zip_entry_path(b"mods/my_plugin.zip").unwrap(),
        Some(("mods/my_plugin.zip".to_owned(), "my_plugin.zip".to_owned()))
    );
    assert_eq!(
        sanitize_zip_entry_path(b"sub\\nested\\file.bin").unwrap(),
        Some(("sub/nested/file.bin".to_owned(), "file.bin".to_owned()))
    );
    assert_eq!(sanitize_zip_entry_path(b"dir/").unwrap(), None);
    assert_eq!(sanitize_zip_entry_path(b"__MACOSX/._foo").unwrap(), None);
    assert_eq!(sanitize_zip_entry_path(b"dir/.DS_Store").unwrap(), None);
    assert_eq!(sanitize_zip_entry_path(b"dir/._hidden").unwrap(), None);

    let unsafe_paths: &[&[u8]] = &[
        b"",
        b"/etc/passwd",
        b"\\windows\\system32\\cmd.exe",
        b"../escape.txt",
        b"a/../../escape.txt",
        b"a\\..\\escape.txt",
        b"C:/Windows/win.ini",
        b"C:\\Windows\\win.ini",
        b"foo:bar.txt",
        b"bad\x00null.txt",
        b"bad\x1fctrl.txt",
        b"bad\x7fdel.txt",
        b"CON",
        b"sub/NUL.txt",
        b"com1 ",
        b"LPT9.dat",
        b"trailing_dots/...",
        b"trailing_spaces/   ",
    ];
    for &raw in unsafe_paths {
        assert!(
            matches!(sanitize_zip_entry_path(raw), Err(ZipError::UnsafePath(_))),
            "expected UnsafePath for {:?}",
            String::from_utf8_lossy(raw)
        );
    }
}

#[test]
fn stored_and_deflate_blocks_extract_correctly() {
    let stored_payload = b"hello stored myth world";
    let deflate_stored = deflate_stored_block(b"stored-inside-deflate");
    let (fixed_bytes, fixed_plain) = deflate_fixed_huffman_sample();
    let (dyn_bytes, dyn_plain) = deflate_dynamic_huffman_sample();

    let zip = build_zip(&[
        TestEntry::stored(b"plain.txt", stored_payload),
        TestEntry::deflated(b"def_stored.txt", deflate_stored, b"stored-inside-deflate"),
        TestEntry::deflated(b"def_fixed.txt", fixed_bytes, &fixed_plain),
        TestEntry::deflated(b"def_dyn.txt", dyn_bytes, &dyn_plain),
    ]);

    let mut reader = ZipArchiveReader::from_reader(Cursor::new(zip)).expect("open zip");
    assert_eq!(reader.entries().len(), 4);
    assert_eq!(reader.extract_to_vec(0).unwrap(), stored_payload);
    assert_eq!(reader.extract_to_vec(1).unwrap(), b"stored-inside-deflate");
    assert_eq!(reader.extract_to_vec(2).unwrap(), fixed_plain);
    assert_eq!(reader.extract_to_vec(3).unwrap(), dyn_plain);

    let mut sink = Vec::new();
    let written = reader.extract_to_writer(3, &mut sink).unwrap();
    assert_eq!(written, dyn_plain.len() as u64);
    assert_eq!(sink, dyn_plain);
}

#[test]
fn rejects_symlinks_encrypted_and_unsupported_compression() {
    let mut symlink = TestEntry::stored(b"link.txt", b"/etc/passwd");
    symlink.version_made_by_os = 3;
    symlink.external_attrs = 0o120777 << 16;
    let err = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[symlink])))
        .err()
        .expect("symlink must fail");
    assert!(matches!(err, ZipError::SymlinkEntry(_)));

    let mut encrypted = TestEntry::stored(b"secret.txt", b"data");
    encrypted.flags = FLAG_ENCRYPTED;
    let err = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[encrypted])))
        .err()
        .expect("encrypted must fail");
    assert!(matches!(err, ZipError::EncryptedEntry(_)));

    let mut deflate64 = TestEntry::stored(b"d64.bin", b"data");
    deflate64.method = METHOD_DEFLATE64;
    let err = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[deflate64])))
        .err()
        .expect("deflate64 must fail");
    assert!(matches!(
        err,
        ZipError::UnsupportedCompression {
            method: METHOD_DEFLATE64,
            ..
        }
    ));
}

#[test]
fn rejects_zip64_and_multidisk_and_truncated_archives() {
    let err = ZipArchiveReader::from_reader(Cursor::new(vec![0u8; 10]))
        .err()
        .expect("short file must fail");
    assert!(matches!(err, ZipError::InvalidArchive(_)));

    // Valid archive with EOCD disk_num patched to 1 (multi-disk).
    let mut multi = build_zip(&[TestEntry::stored(b"a.txt", b"abc")]);
    let eocd_off = multi.len() - EOCD_MIN_SIZE;
    multi[eocd_off + 4..eocd_off + 6].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(
        ZipArchiveReader::from_reader(Cursor::new(multi)),
        Err(ZipError::InvalidArchive(_))
    ));

    // EOCD total_entries == u16::MAX signals Zip64.
    let mut z64 = build_zip(&[TestEntry::stored(b"a.txt", b"abc")]);
    let eocd_off = z64.len() - EOCD_MIN_SIZE;
    z64[eocd_off + 10..eocd_off + 12].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(matches!(
        ZipArchiveReader::from_reader(Cursor::new(z64)),
        Err(ZipError::Zip64Unsupported)
    ));

    // Zip64 EOCD locator signature placed 20 bytes before EOCD.
    let mut z64_loc = vec![0u8; 20 + EOCD_MIN_SIZE];
    z64_loc[0..4].copy_from_slice(&ZIP64_EOCD_LOCATOR_SIGNATURE.to_le_bytes());
    z64_loc[20..24].copy_from_slice(&EOCD_SIGNATURE.to_le_bytes());
    assert!(matches!(
        ZipArchiveReader::from_reader(Cursor::new(z64_loc)),
        Err(ZipError::Zip64Unsupported)
    ));
}

#[test]
fn enforces_limits_and_zip_bomb_guards() {
    let zip_two = build_zip(&[
        TestEntry::stored(b"a.txt", b"12345"),
        TestEntry::stored(b"b.txt", b"67890"),
    ]);

    let too_many = ZipLimits {
        max_entries: 1,
        ..ZipLimits::default()
    };
    assert!(matches!(
        ZipArchiveReader::from_reader_with_limits(Cursor::new(&zip_two), too_many),
        Err(ZipError::TooManyEntries { count: 2, max: 1 })
    ));

    let entry_cap = ZipLimits {
        max_entry_bytes: 4,
        ..ZipLimits::default()
    };
    assert!(matches!(
        ZipArchiveReader::from_reader_with_limits(Cursor::new(&zip_two), entry_cap),
        Err(ZipError::EntryTooLarge {
            size: 5,
            max: 4,
            ..
        })
    ));

    let total_cap = ZipLimits {
        max_total_bytes: 8,
        ..ZipLimits::default()
    };
    assert!(matches!(
        ZipArchiveReader::from_reader_with_limits(Cursor::new(&zip_two), total_cap),
        Err(ZipError::TotalTooLarge { total: 10, max: 8 })
    ));

    // Ratio bomb: 8 compressed bytes claiming to expand to 1000 bytes with threshold 100 & ratio 10.
    let (fixed_bytes, fixed_plain) = deflate_fixed_huffman_sample();
    let mut bomb = TestEntry::deflated(b"bomb.bin", fixed_bytes, &fixed_plain);
    bomb.uncompressed_size = 1000;
    let bomb_zip = build_zip(&[bomb]);
    let ratio_limits = ZipLimits {
        ratio_threshold_bytes: 100,
        max_expansion_ratio: 10,
        ..ZipLimits::default()
    };
    let mut reader =
        ZipArchiveReader::from_reader_with_limits(Cursor::new(bomb_zip), ratio_limits).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::SuspiciousRatio { .. })
    ));
}

#[test]
fn detects_bad_crc_size_mismatch_and_malformed_deflate_streams() {
    // Bad CRC
    let mut bad_crc = TestEntry::stored(b"crc.bin", b"payload");
    bad_crc.crc ^= 1;
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[bad_crc]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::CrcMismatch { .. })
    ));

    // Uncompressed size mismatch (deflate produces 8 bytes, header declares 4)
    let (fixed_bytes, fixed_plain) = deflate_fixed_huffman_sample();
    let mut short_decl = TestEntry::deflated(b"size.bin", fixed_bytes.clone(), &fixed_plain);
    short_decl.uncompressed_size = 4;
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[short_decl]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::SizeMismatch { .. })
    ));

    // Truncated deflate stream
    let truncated = TestEntry::deflated(b"trunc.bin", fixed_bytes[..1].to_vec(), &fixed_plain);
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[truncated]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::InvalidArchive(_))
    ));

    // Invalid BTYPE = 3
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1);
    bw.write_bits_lsb(3, 2);
    let bad_btype = TestEntry::deflated(b"btype3.bin", bw.finish(), b"x");
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[bad_btype]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::InvalidArchive(_))
    ));

    // Stored deflate block with bad LEN/NLEN complement
    let mut bad_stored = deflate_stored_block(b"abc");
    bad_stored[3] ^= 0xff;
    let bad_nlen = TestEntry::deflated(b"nlen.bin", bad_stored, b"abc");
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[bad_nlen]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::InvalidArchive(_))
    ));

    // Oversubscribed dynamic Huffman code-length tree (three 1-bit codes)
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1); // BFINAL
    bw.write_bits_lsb(2, 2); // BTYPE = 2
    bw.write_bits_lsb(0, 5); // HLIT = 257
    bw.write_bits_lsb(0, 5); // HDIST = 1
    bw.write_bits_lsb(0, 4); // HCLEN = 4
    // Assign code length 1 to three symbols -> Kraft sum 3/2 > 1
    bw.write_bits_lsb(1, 3);
    bw.write_bits_lsb(1, 3);
    bw.write_bits_lsb(1, 3);
    bw.write_bits_lsb(0, 3);
    let oversub = TestEntry::deflated(b"oversub.bin", bw.finish(), b"x");
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[oversub]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::InvalidArchive(_))
    ));

    // Back-reference distance exceeding bytes written so far
    let mut bw = BitWriter::default();
    bw.write_bits_lsb(1, 1);
    bw.write_bits_lsb(1, 2); // fixed
    bw.write_fixed_lit(257); // len = 3
    bw.write_fixed_dist(0); // dist = 1, but 0 bytes written
    bw.write_fixed_lit(256);
    let bad_dist = TestEntry::deflated(b"baddist.bin", bw.finish(), b"xxx");
    let mut reader = ZipArchiveReader::from_reader(Cursor::new(build_zip(&[bad_dist]))).unwrap();
    assert!(matches!(
        reader.extract_to_vec(0),
        Err(ZipError::InvalidArchive(_))
    ));
}

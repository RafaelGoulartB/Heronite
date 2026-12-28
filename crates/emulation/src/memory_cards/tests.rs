//! All disk images, disc IDs and emulator installations here are synthetic.

use std::fs;

use heronite_data::models::{LocalGameMeta, LocalGameRom, LocalMetaFile};
use heronite_data::{json_store, DataPaths};
use heronite_launch::emulators::UserEmulator;
use tempfile::tempdir;

use super::*;
use crate::disc_id::tests::{dir_record, IsoBuilder};
use crate::HostEnv;

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn copy(data: &mut [u8], at: usize, value: &[u8]) {
    data[at..at + value.len()].copy_from_slice(value);
}

fn checksum(data: &mut [u8], frame: usize) {
    let first = frame * 128;
    data[first + 127] = data[first..first + 127].iter().fold(0, |sum, b| sum ^ b);
}

fn ps1_image(empty: bool) -> Vec<u8> {
    let mut data = vec![0; 131072];
    copy(&mut data, 0, b"MC");
    for i in 1..=15 {
        data[i * 128] = 0xa0;
        copy(&mut data, i * 128 + 8, &[255, 255]);
    }
    if !empty {
        // The first block is followed by block 11, then block 3.
        data[128] = 0x51;
        put(&mut data, 132, 3 * 8192);
        data[136..138].copy_from_slice(&[10, 0]);
        copy(&mut data, 138, b"BASLUS-01234SAVE");
        data[11 * 128] = 0x52;
        copy(&mut data, 11 * 128 + 8, &[2, 0]);
        data[3 * 128] = 0x53;
        data[5 * 128] = 0xa1;
        copy(&mut data, 8192, b"SC\x11\x03");
        copy(&mut data, 8196, &SHIFT_JIS.encode("Ｈｅｒｏ　テスト").0);
        data[11 * 8192..12 * 8192].fill(0xab);
        data[3 * 8192..4 * 8192].fill(0xcd);
    }
    for i in 0..=15 {
        checksum(&mut data, i);
    }
    data
}

#[test]
fn ps1_decodes_titles_follows_fragmented_blocks_and_exports_a_snapshot() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("shared_card_1.mcd");
    let data = ps1_image(false);
    fs::write(&path, &data).unwrap();
    let card = MemoryCard::open(&path).unwrap();
    assert_eq!(card.system, System::Ps1);
    assert_eq!((card.free, card.capacity), (Some(12 * 8192), 15 * 8192));
    assert_eq!(card.saves().len(), 1);
    let save = &card.saves()[0];
    assert_eq!(save.title.as_deref(), Some("Hero テスト"));
    assert_eq!(save.serial.as_deref(), Some("SLUS-01234"));
    assert_eq!((save.blocks(), save.bytes), (Some(3), 24576));

    let first = card.export(0, tmp.path()).unwrap();
    assert_eq!(first.extension().unwrap(), "mcs");
    assert_eq!(fs::read(&path).unwrap(), data);
    let expected = [&data[128..256], &data[8192..16384], &data[11 * 8192..12 * 8192], &data[3 * 8192..4 * 8192]].concat();
    assert_eq!(fs::read(&first).unwrap(), expected);

    fs::write(&first, b"keep existing export").unwrap();
    fs::write(&path, ps1_image(true)).unwrap();
    let second = card.export(0, tmp.path()).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read(&first).unwrap(), b"keep existing export");
    assert_eq!(fs::read(second).unwrap(), expected);
    assert_eq!(fs::read(path).unwrap(), ps1_image(true));
    assert!(card.export(5, tmp.path()).is_err());
}

#[test]
fn ps1_recognizes_headered_and_empty_cards_and_keeps_names_inside_destination() {
    for (magic, offset) in [(b"VgsM".as_slice(), 64), (b"PSV".as_slice(), 256), (b"123-456-STD".as_slice(), 3904)] {
        let mut image = vec![0; offset];
        copy(&mut image, 0, magic);
        image.extend(ps1_image(true));
        let card = ps1::parse(image).unwrap();
        assert_eq!(card.free, Some(card.capacity));
        assert!(card.saves().is_empty());
    }
    let mut data = ps1_image(false);
    copy(&mut data, 138, b"../../dir\\file:bad\0");
    checksum(&mut data, 1);
    let tmp = tempdir().unwrap();
    let export = ps1::parse(data).unwrap().export(0, tmp.path()).unwrap();
    assert_eq!(export.parent(), Some(tmp.path()));
    assert!(!export.file_stem().unwrap().to_str().unwrap().contains(['.', ':', '/', '\\']));
}

#[test]
fn concurrent_exports_do_not_overwrite_each_other_or_the_card() {
    let tmp = tempdir().unwrap();
    // A manually chosen input can have any extension, even the target name.
    let path = tmp.path().join("PS1-BASLUS-01234SAVE.mcs");
    let data = ps1_image(false);
    fs::write(&path, &data).unwrap();
    let card = MemoryCard::open(&path).unwrap();
    assert!(card.export(0, &path).is_err());
    let names = std::thread::scope(|scope| {
        let tasks: Vec<_> = (0..4).map(|_| scope.spawn(|| card.export(0, tmp.path()).unwrap())).collect();
        tasks.into_iter().map(|task| task.join().unwrap()).collect::<HashSet<_>>()
    });
    assert_eq!(names.len(), 4);
    assert!(!names.contains(&path));
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 5);
    for name in names {
        let output = fs::read(name).unwrap();
        assert_eq!(output.len(), 128 + 3 * 8192);
        assert_eq!(&output[..128], &data[128..256]);
    }
}

fn single_block(data: &mut [u8], block: usize, name: &[u8]) {
    let frame = block * 128;
    data[frame] = 0x51;
    put(data, frame + 4, 8192);
    copy(data, frame + 10, name);
    data[block * 8192..(block + 1) * 8192].fill(block as u8);
    checksum(data, block);
}

#[test]
fn ps1_distinguishes_a_damaged_header_from_damage_to_an_individual_save() {
    let mut image = ps1_image(false);
    image[127] ^= 1;
    assert!(matches!(ps1::parse(image), Err(CardError::Corrupt)));
    let tmp = tempdir().unwrap();
    for (frame, at, value) in [(11, 8, 0), (1, 8, 15), (11, 0, 0x53), (1, 5, 0x20), (1, 127, 0)] {
        let mut data = ps1_image(false);
        single_block(&mut data, 2, b"TRAINING");
        if at == 127 {
            data[frame * 128 + at] ^= 1;
        } else {
            data[frame * 128 + at] = value;
            checksum(&mut data, frame);
        }
        let card = ps1::parse(data).unwrap();
        assert!(card.saves()[0].is_damaged(), "frame {frame} at {at}");
        assert!(card.export(0, tmp.path()).is_err());
        assert_eq!(card.free, None);
        let output = fs::read(card.export(1, tmp.path()).unwrap()).unwrap();
        assert_eq!(&output[128..], &[2; 8192]);
    }
}

#[test]
fn ps1_orphans_and_bad_free_entries_do_not_block_an_intact_save() {
    for orphan in [true, false] {
        let mut image = ps1_image(false);
        if orphan {
            image[4 * 128] = 0x52;
            checksum(&mut image, 4);
        } else {
            image[4 * 128 + 127] ^= 1;
        }
        let card = ps1::parse(image).unwrap();
        assert_eq!(card.free, None);
        assert!(card.saves()[0].can_export());
    }
}

#[test]
fn ps1_a_bad_link_cannot_claim_another_saves_first_block() {
    let mut image = ps1_image(false);
    single_block(&mut image, 2, b"TRAINING");
    copy(&mut image, 136, &[1, 0]);
    checksum(&mut image, 1);
    let card = ps1::parse(image).unwrap();
    assert!(card.saves()[0].is_damaged());
    let tmp = tempdir().unwrap();
    assert_eq!(&fs::read(card.export(1, tmp.path()).unwrap()).unwrap()[128..], &[2; 8192]);
}

#[test]
fn ps1_crosslinked_saves_are_both_disabled_but_other_saves_remain_grouped_and_exportable() {
    let mut image = ps1_image(false);
    single_block(&mut image, 2, b"BESLES-52360");
    single_block(&mut image, 4, b"BASLUS-01234OTHER");
    single_block(&mut image, 6, b"TRAINING");
    put(&mut image, 4 * 128 + 4, 3 * 8192);
    copy(&mut image, 4 * 128 + 8, &[10, 0]);
    checksum(&mut image, 4);
    let card = ps1::parse(image).unwrap();
    assert_eq!(card.saves().iter().map(Save::can_export).collect::<Vec<_>>(), [true, false, false, true]);
    assert_eq!(card.saves()[0].serial.as_deref(), Some("SLES-52360"));
    let tmp = tempdir().unwrap();
    for i in [1, 2] {
        assert!(card.export(i, tmp.path()).is_err());
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    assert_eq!(&fs::read(card.export(3, tmp.path()).unwrap()).unwrap()[128..], &[6; 8192]);
}

#[test]
fn ps1_exports_a_save_filling_the_entire_card() {
    let mut image = ps1_image(true);
    for block in 1..=15 {
        let frame = block * 128;
        image[frame] = match block {
            1 => 0x51,
            15 => 0x53,
            _ => 0x52,
        };
        if block < 15 {
            copy(&mut image, frame + 8, &[block as u8, 0]);
        }
        image[block * 8192..(block + 1) * 8192].fill(block as u8);
        checksum(&mut image, block);
    }
    put(&mut image, 132, 15 * 8192);
    copy(&mut image, 138, b"BASLUS-01234");
    checksum(&mut image, 1);
    let card = ps1::parse(image.clone()).unwrap();
    assert_eq!(card.free, Some(0));
    let tmp = tempdir().unwrap();
    let actual = fs::read(card.export(0, tmp.path()).unwrap()).unwrap();
    assert_eq!(actual, [&image[128..256], &image[8192..]].concat());
}

const fn cluster(index: usize) -> usize {
    (41 + index) * 1024
}

const fn fat(index: usize) -> usize {
    9 * 1024 + 4 * index
}

fn entry(data: &mut [u8], at: usize, name: &str, dir: bool, length: u32, first: u32) {
    put(data, at, if dir { 0x8427 } else { 0x8497 });
    put(data, at + 4, length);
    copy(data, at + 8, &[0, 4, 3, 2, 1, 1, 0xea, 7]);
    put(data, at + 16, first);
    copy(data, at + 24, &[0, 5, 3, 2, 1, 1, 0xea, 7]);
    put(data, at + 32, 0x1234);
    copy(data, at + 64, name.as_bytes());
}

fn ps2_image(empty: bool) -> Vec<u8> {
    let mut data = vec![0; 8 * 1024 * 1024];
    copy(&mut data, 0, b"Sony PS2 Memory Card Format 1.2.0.0");
    copy(&mut data, 40, &[0, 2, 2, 0, 16, 0]);
    for (at, value) in [(48, 8192), (52, 41), (56, 8135), (64, 1023), (68, 1022), (80, 8)] {
        put(&mut data, at, value);
    }
    data[208..336].fill(0xff);
    data[336] = 2;
    for i in 0..32 {
        put(&mut data, 8192 + i * 4, 9 + i as u32);
    }
    for i in 0..8135 {
        put(&mut data, fat(i), 0x7fff_ffff);
    }
    entry(&mut data, cluster(0), ".", true, if empty { 2 } else { 4 }, 0);
    entry(&mut data, cluster(0) + 512, "..", true, 0, 0);
    put(&mut data, fat(0), u32::MAX);
    if empty {
        return data;
    }
    // Root and save directories span clusters. One directory slot is deleted.
    for (i, next) in [(0, 4), (3, 1), (1, 7), (5, 517)] {
        put(&mut data, fat(i), 0x8000_0000 | next);
    }
    for i in [4, 7, 2, 517] {
        put(&mut data, fat(i), u32::MAX);
    }
    entry(&mut data, cluster(4), "BESLES-52360-A", true, 6, 3);
    entry(&mut data, cluster(3), ".", true, 0, 0);
    entry(&mut data, cluster(3) + 512, "..", true, 0, 0);
    entry(&mut data, cluster(1), "icon.sys", false, 964, 2);
    entry(&mut data, cluster(1) + 512, "gone", false, 100, 2);
    data[cluster(1) + 513] &= 0x7f;
    entry(&mut data, cluster(7), "progress.bin", false, 1247, 5);
    entry(&mut data, cluster(7) + 512, "flag", false, 0, u32::MAX);
    copy(&mut data, cluster(2), b"PS2D\0\0\x05\0");
    copy(&mut data, cluster(2) + 192, b"OrbitSlot 2");
    data[cluster(5)..cluster(6)].fill(0x5b);
    data[cluster(517)..cluster(518)].fill(0x97);
    data
}

#[test]
fn ps2_exports_all_live_files_with_metadata_lengths_and_cluster_padding() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("Mcd001.ps2");
    let data = ps2_image(false);
    let mut raw = Vec::new();
    for page in data.as_chunks::<512>().0 {
        raw.extend_from_slice(page);
        raw.extend_from_slice(&[0xeb; 16]);
    }
    for source in [&data, &raw] {
        fs::write(&path, source).unwrap();
        let card = MemoryCard::open(&path).unwrap();
        assert_eq!(card.system, System::Ps2);
        assert_eq!((card.free, card.capacity), (Some(7993 * 1024), 8000 * 1024));
        assert_eq!(card.saves().len(), 1);
        let save = &card.saves()[0];
        assert_eq!(save.file_count(), Some(3));
        assert_eq!(save.bytes, 964 + 1247);
        assert_eq!(save.serial.as_deref(), Some("SLES-52360"));
        assert_eq!(save.title.as_deref(), Some("Orbit Slot 2"));
        let output = card.export(0, tmp.path()).unwrap();
        assert_eq!(output.extension().unwrap(), "psu");
        assert_eq!(fs::read(&path).unwrap(), *source);
        let bytes = fs::read(output).unwrap();
        // Read as a standalone PSU. Every file has its own 1 KiB alignment.
        assert_eq!(bytes.len(), 6144);
        for (at, name, mode, length) in [
            (0, "BESLES-52360-A", 0x8427u16, 5u32),
            (512, ".", 0x8427, 0),
            (1024, "..", 0x8427, 0),
            (1536, "icon.sys", 0x8497, 964),
            (3072, "progress.bin", 0x8497, 1247),
            (5632, "flag", 0x8497, 0),
        ] {
            assert_eq!(bytes[at..at + 2], mode.to_le_bytes());
            assert_eq!(bytes[at + 4..at + 8], length.to_le_bytes());
            assert_eq!(bytes[at + 16..at + 24], [0; 8]);
            assert_eq!(&bytes[at + 64..at + 64 + name.len()], name.as_bytes());
        }
        assert_eq!(bytes[3096..3108], data[cluster(7) + 24..cluster(7) + 36]);
        assert_eq!(bytes[2048..3012], data[cluster(2)..cluster(2) + 964]);
        assert_eq!(bytes[3012..3072], [0; 60]);
        assert_eq!(bytes[3584..4608], [0x5b; 1024]);
        assert_eq!(bytes[4608..4831], [0x97; 223]);
        assert!(bytes[4831..5632].iter().all(|&b| b == 0));
    }
}

#[test]
fn ps2_rejects_invalid_tables_root_chains_and_truncation() {
    let image = ps2_image(false);
    for (at, value) in [
        (52, 8193),
        (56, u32::MAX),
        (60, 8135),
        (80, u32::MAX),
        (8192, 8),
        (fat(0), 0x8000_0000),
        (cluster(0) + 4, u32::MAX),
        (cluster(0) + 64, 0),
        (0xd0, 1024),
    ] {
        let mut data = image.clone();
        put(&mut data, at, value);
        assert!(matches!(ps2::parse(data), Err(CardError::Corrupt)), "at {at}");
    }
    assert!(matches!(ps2::parse(image[..image.len() - 1].to_vec()), Err(CardError::Corrupt)));
}

fn second_save(image: &mut [u8]) {
    entry(image, cluster(4) + 512, "OTHER", true, 3, 10);
    put(image, fat(10), 0x8000_000b);
    put(image, fat(11), u32::MAX);
    put(image, fat(12), u32::MAX);
    entry(image, cluster(10), ".", true, 0, 0);
    entry(image, cluster(10) + 512, "..", true, 0, 0);
    entry(image, cluster(11), "data", false, 5, 12);
    copy(image, cluster(12), b"hello");
}

#[test]
fn ps2_isolates_damaged_saves_and_never_exports_shared_clusters() {
    let tmp = tempdir().unwrap();
    let mut image = ps2_image(false);
    second_save(&mut image);
    for (at, value) in [
        (fat(3), 0x7fff_ffff),
        (fat(3), 0x8000_0003),
        (fat(5), 0x8000_0002),
        (fat(5), u32::MAX),
        (fat(517), 0x8000_000e),
        (cluster(4) + 4, u32::MAX),
        (cluster(7) + 4, u32::MAX),
        (cluster(7) + 64, 0x002f_2e2e),
        (cluster(7) + 16, 0),
    ] {
        let mut data = image.clone();
        put(&mut data, at, value);
        let card = ps2::parse(data).unwrap();
        assert!(card.saves()[0].is_damaged(), "at {at}");
        assert_eq!(card.free, None);
        assert!(card.export(0, tmp.path()).is_err());
        let output = fs::read(card.export(1, tmp.path()).unwrap()).unwrap();
        assert_eq!(&output[64..69], b"OTHER");
        assert_eq!(&output[2048..2053], b"hello");
    }
    // Replace OTHER's data pointer with a cluster owned by the first save.
    put(&mut image, cluster(11) + 16, 517);
    let card = ps2::parse(image).unwrap();
    assert_eq!(card.saves().len(), 2);
    assert!(card.saves().iter().all(Save::is_damaged));
}

#[test]
fn ps2_only_reads_declared_entries_after_an_interrupted_root_extension() {
    let mut image = ps2_image(false);
    put(&mut image, fat(4), 0x8000_000c);
    put(&mut image, fat(12), u32::MAX);
    entry(&mut image, cluster(12), "stale", true, 6, 3);
    let card = ps2::parse(image).unwrap();
    assert_eq!(card.free, None);
    assert_eq!(card.saves().len(), 1);
    assert!(card.saves()[0].can_export());
    let tmp = tempdir().unwrap();
    assert_eq!(fs::read(card.export(0, tmp.path()).unwrap()).unwrap().len(), 6144);

    let mut image = ps2_image(false);
    put(&mut image, fat(7), 0x8000_000c);
    put(&mut image, fat(12), u32::MAX);
    assert!(ps2::parse(image).unwrap().saves()[0].is_damaged());
}

#[test]
fn ps2_reads_larger_cards_older_superblocks_and_replacement_clusters() {
    for size in [8usize, 16, 32, 64] {
        let clusters = size * 1024;
        let base = 9 + clusters / 256;
        let count = clusters - base - 16;
        let mut image = ps2_image(true);
        image.resize(clusters * 1024, 0);
        image.copy_within(cluster(0)..cluster(1), base * 1024);
        put(&mut image, 48, clusters as u32);
        put(&mut image, 52, base as u32);
        put(&mut image, 56, count as u32);
        put(&mut image, 64, (clusters / 8 - 1) as u32);
        put(&mut image, 68, (clusters / 8 - 2) as u32);
        if size == 8 {
            copy(&mut image, 28, b"1.1");
            put(&mut image, 56, (base + count) as u32);
        }
        for j in 0..count.div_ceil(256) {
            put(&mut image, 8192 + j * 4, (9 + j) as u32);
        }
        for i in 1..count {
            put(&mut image, fat(i), 0x7fff_ffff);
        }
        // A bad erase block is replaced from the reserved tail.
        put(&mut image, 0xd0, (base / 8 + 1) as u32);
        let card = ps2::parse(image).unwrap();
        assert_eq!(card.capacity, (clusters / 1000 * 1000) * 1024);
        assert_eq!(card.free, Some(card.capacity));
        assert!(card.saves().is_empty());
    }
}

#[test]
fn ps2_distinguishes_empty_cards_from_non_exportable_nested_saves() {
    let empty = ps2::parse(ps2_image(true)).unwrap();
    assert!(empty.saves().is_empty());
    let mut data = ps2_image(false);
    entry(&mut data, cluster(7) + 512, "nested", true, 2, 10);
    put(&mut data, fat(10), u32::MAX);
    entry(&mut data, cluster(10), ".", true, 0, 0);
    entry(&mut data, cluster(10) + 512, "..", true, 0, 0);
    let card = ps2::parse(data).unwrap();
    assert!(!card.saves()[0].can_export());
    assert!(!card.saves()[0].is_damaged());
    let tmp = tempdir().unwrap();
    assert!(card.export(0, tmp.path()).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn invalid_and_unformatted_inputs_are_not_empty_save_lists() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("test.mcd");
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Read(_))));
    assert!(matches!(MemoryCard::open(tmp.path()), Err(CardError::Unsupported)));
    fs::write(&path, b"MC").unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Corrupt)));
    fs::write(&path, b"not a card").unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Unsupported)));
    fs::write(&path, ps2::MAGIC).unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Corrupt)));
    fs::write(&path, vec![0x43; 131072]).unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Unsupported)));
    fs::write(&path, vec![0xff; 131072]).unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Unformatted)));
    File::create(&path).unwrap().set_len(128 * 1024 * 1024).unwrap();
    assert!(matches!(MemoryCard::open(&path), Err(CardError::Unsupported)));
}

#[test]
fn second_pass_detects_changed_data_even_when_the_timestamp_and_size_match() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("card.mcd");
    let original = ps1_image(false);
    fs::write(&path, &original).unwrap();
    let reader = File::open(&path).unwrap();
    let before = reader.metadata().unwrap();
    assert!(unchanged(&reader, &before, &original).unwrap());

    // Change only the payload of the second, non-contiguous save block.
    let mut changed = original.clone();
    let at = 11 * 8192 + 123;
    changed[at] ^= 1;
    let mut writer = File::options().write(true).open(&path).unwrap();
    writer.seek(io::SeekFrom::Start(at as u64)).unwrap();
    writer.write_all(&[changed[at]]).unwrap();
    drop(writer);
    File::options().write(true).open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
    let after = reader.metadata().unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    assert!(!unchanged(&reader, &before, &original).unwrap());
    assert!(unchanged(&reader, &before, &changed).unwrap());
}

#[test]
fn snapshot_rejects_in_place_writes_and_size_changes() {
    use std::time::{Duration, SystemTime};
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("card.mcd");
    fs::write(&path, ps1_image(true)).unwrap();
    let before = fs::metadata(&path).unwrap();
    let writer = File::options().write(true).open(&path).unwrap();
    writer.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)).unwrap();
    assert!(snapshot(&File::open(&path).unwrap(), before).unwrap().is_none());
    let before = fs::metadata(&path).unwrap();
    writer.set_len(65536).unwrap();
    assert!(snapshot(&File::open(&path).unwrap(), before).unwrap().is_none());
}

fn install(path: &Path, name: &str, contents: &str) -> PathBuf {
    let file = path.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, contents).unwrap();
    file
}

#[test]
fn finds_shared_per_game_portable_and_configured_cards_once_without_states() {
    let tmp = tempdir().unwrap();
    let env = HostEnv::sandbox(tmp.path(), tmp.path());
    let duck = if cfg!(windows) { env.documents.join("DuckStation") } else { env.xdg_data_home().join("duckstation") };
    let pcsx = if cfg!(windows) { env.documents.join("PCSX2") } else { env.xdg_config_home().join("PCSX2") };
    let portable = tmp.path().join("Portable");
    let shared = install(&duck, "custom/cards/shared.MCD", "");
    let per_game = install(&duck, "custom/cards/SLUS-01234_1.mcd", "");
    let absolute = install(tmp.path(), "Elsewhere/archive.card", "");
    install(&duck, "custom/cards/SLUS-01234_1.sav", "");
    install(&duck, "custom/cards/export.mcs", "");
    install(
        &duck,
        "settings.ini",
        &format!("[MemoryCards]\nDirectory = custom/cards\nCard1Path=shared.MCD\nCard2Path={}", absolute.display()),
    );
    let default = install(&pcsx, "memcards/Mcd001.ps2", "");
    install(&pcsx, "memcards/Game (12345678).00.p2s", "");
    install(&pcsx, "memcards/export.psu", "");
    install(&portable, "portable.ini", "");
    install(&portable, "inis/PCSX2.ini", "[Folders]\nMemoryCards=~/cards\n[MemoryCards]\nSlot1_Filename=sub/slot.ps2");
    let slot = install(tmp.path(), "cards/sub/slot.ps2", "");
    let other = install(tmp.path(), "cards/other.ps2", "");
    let emulator = UserEmulator {
        definition_id: "custom".into(),
        name: "PCSX2".into(),
        executable: portable.join("pcsx2-qt").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let cards = discover(&env, &[emulator]);
    assert_eq!(cards.len(), 6);
    assert!(cards[..3].iter().all(|c| c.system == Some(System::Ps1)));
    assert!(cards[3..].iter().all(|c| c.system == Some(System::Ps2)));
    for path in [shared, per_game, absolute, default, slot, other] {
        assert!(cards.iter().any(|c| c.path == path), "missing {}", path.display());
    }
}

#[cfg(not(windows))]
#[test]
fn pcsx2_portable_appimage_uses_a_sibling_profile() {
    let tmp = tempdir().unwrap();
    let env = HostEnv::sandbox(tmp.path(), tmp.path());
    let apps = tmp.path().join("Applications");
    install(&apps, "PCSX2/inis/PCSX2.ini", "[Folders]\nMemoryCards=custom");
    let card = install(&apps, "PCSX2/custom/Mcd001.ps2", "");
    let emulator = UserEmulator {
        executable: apps.join("pcsx2.AppImage").to_string_lossy().into_owned(),
        definition_id: "pcsx2".into(),
        ..Default::default()
    };
    let found = discover(&env, &[emulator]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, card);
}

#[cfg(not(windows))]
#[test]
fn discovers_flatpak_paths_without_registration_and_deduplicates_symlinks() {
    let tmp = tempdir().unwrap();
    let env = HostEnv::sandbox(tmp.path(), tmp.path());
    let duck = install(tmp.path(), ".var/app/org.duckstation.DuckStation/data/duckstation/memcards/one.mcd", "");
    let flatpak = tmp.path().join(".var/app/org.duckstation.DuckStation/config/duckstation");
    install(&flatpak, "settings.ini", "[MemoryCards]\nDirectory=custom");
    let configured = install(&flatpak, "custom/shared_card_1.mcd", "");
    let pcsx = install(tmp.path(), ".var/app/net.pcsx2.PCSX2/config/PCSX2/memcards/two.ps2", "");
    std::os::unix::fs::symlink(&duck, pcsx.with_file_name("duplicate.mcd")).unwrap();
    let paths = discover(&env, &[]);
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().any(|c| c.path == pcsx));
    assert!(paths.iter().any(|c| c.path == configured));
    assert!(paths.iter().any(|c| c.path.canonicalize().unwrap() == duck.canonicalize().unwrap()));
}

#[test]
fn portable_settings_and_multitap_slots_can_redirect_the_card_directory() {
    let tmp = tempdir().unwrap();
    let env = HostEnv::sandbox(tmp.path(), tmp.path());
    let duck = tmp.path().join("Portable DuckStation");
    let pcsx = tmp.path().join("Portable PCSX2");
    install(&duck, "settings.ini", "[MemoryCards]\nCard1Path=custom.card");
    let ps1 = install(&duck, "memcards/custom.card", "");
    install(&pcsx, "portable.txt", "  profile\n");
    install(&pcsx, "profile/inis/PCSX2.ini", "[MemoryCards]\nMultitap2_Slot3_Filename=sub/slot3.card");
    let ps2 = install(&pcsx, "profile/memcards/sub/slot3.card", "");
    let folder = install(&pcsx, "profile/memcards/Folder Card/_pcsx2_superblock", "");
    let emulator = |id: &str, dir: &Path| UserEmulator {
        definition_id: id.into(),
        executable: dir.join(id).to_string_lossy().into_owned(),
        ..Default::default()
    };
    let cards = discover(&env, &[emulator("duckstation", &duck), emulator("pcsx2", &pcsx)]);
    assert_eq!(cards.len(), 3);
    assert!(cards.iter().any(|c| c.path == ps1));
    assert!(cards.iter().any(|c| c.path == ps2));
    assert!(cards.iter().any(|c| c.path == folder.parent().unwrap()));
    assert!(matches!(MemoryCard::open(folder.parent().unwrap()), Err(CardError::Unsupported)));
}

#[test]
fn matches_disc_and_cache_serials_only_within_one_system_and_without_ambiguity() {
    let tmp = tempdir().unwrap();
    let env = HostEnv::sandbox(tmp.path(), tmp.path());
    let paths = DataPaths::at(tmp.path().join("library"));
    let mut iso = IsoBuilder::new();
    let (lba, size) = iso.add_file(b"BOOT2 = cdrom0:\\SLES_523.60;1\r\n");
    let disc = tmp.path().join("orbit.iso");
    fs::write(&disc, iso.finish(vec![dir_record("SYSTEM.CNF;1", false, lba, size)], false)).unwrap();
    let disc = disc.to_string_lossy().to_string();
    let game = |platform: &str, title: &str, path: &str| LocalGameMeta {
        title: title.into(),
        launch_kind: "emulator".into(),
        platform_id: Some(platform.into()),
        roms: Some(vec![LocalGameRom { path: path.into(), ..Default::default() }]),
        ..Default::default()
    };
    let mut library = LocalMetaFile::default();
    library.games.insert("a".into(), game("sony_playstation2", "Orbit", &disc));
    let compressed = tmp.path().join("hero.chd").to_string_lossy().to_string();
    library.games.insert("b".into(), game("sony_playstation", "Hero", &compressed));
    let duck = if cfg!(windows) { env.local_appdata.join("DuckStation") } else { env.xdg_data_home().join("duckstation") };
    let cache = install(&duck, "cache/gamelist.cache", "");
    let mut bytes = (compressed.len() as u32).to_le_bytes().to_vec();
    bytes.extend(compressed.as_bytes());
    bytes.extend(10u32.to_le_bytes());
    bytes.extend(b"SLUS-01234");
    fs::write(cache, &bytes).unwrap();
    json_store::write(&paths.local_meta(), &library).unwrap();
    let index = GameIndex::load(&paths, &env, &[], &|| false);
    // Stop before the second disc. Even the first match may still be ambiguous.
    let checks = std::cell::Cell::new(0);
    let cancelled = GameIndex::load(&paths, &env, &[], &|| {
        checks.set(checks.get() + 1);
        checks.get() >= 3
    });
    assert_eq!(checks.get(), 3);
    assert_eq!(cancelled.title(System::Ps2, "SLES-52360"), None);
    assert_eq!(index.title(System::Ps1, "SLUS-01234"), Some("Hero"));
    assert_eq!(index.title(System::Ps2, "SLUS-01234"), None);
    assert_eq!(index.title(System::Ps2, "SLES-52360"), Some("Orbit"));
    let playlist = install(tmp.path(), "series.m3u", "#EXTM3U\nhero.chd\n");
    library.games.insert("b".into(), game("sony_playstation", "Hero", &playlist.to_string_lossy()));
    library.games.insert("c".into(), game("sony_playstation2", "Conflict", &disc));
    json_store::write(&paths.local_meta(), &library).unwrap();
    let playlist_index = GameIndex::load(&paths, &env, &[], &|| false);
    assert_eq!(playlist_index.title(System::Ps1, "SLUS-01234"), Some("Hero"));
    assert_eq!(playlist_index.title(System::Ps2, "SLES-52360"), None);
    let other = if cfg!(windows) { env.documents.join("DuckStation") } else { env.xdg_config_home().join("duckstation") };
    let cache = install(&other, "cache/gamelist.cache", "");
    *bytes.last_mut().unwrap() = b'5';
    fs::write(cache, bytes).unwrap();
    let conflicting = GameIndex::load(&paths, &env, &[], &|| false);
    assert_eq!(conflicting.title(System::Ps1, "SLUS-01234"), None);
    assert_eq!(conflicting.title(System::Ps1, "SLUS-01235"), None);
    assert_eq!(library::save_serial("BADATA-SYSTEM"), None);
    assert_eq!(library::save_serial("unrelated-SLUS-01234"), None);
}

#[test]
fn circular_playlists_have_no_match() {
    let tmp = tempdir().unwrap();
    let first = install(tmp.path(), "a.m3u", "b.m3u");
    install(tmp.path(), "b.m3u", "a.m3u");
    assert!(crate::disc_id::read_playstation_serial(&first).is_none());
}

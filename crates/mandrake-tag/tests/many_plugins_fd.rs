use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use mandrake_common::FourCC;
use mandrake_tag::mesh_links::{CampaignTags, MESH_HEADER_SIZE};
use mandrake_tag::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("mandrake_{prefix}_{}_{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn synthetic_plugin(index: usize) -> Vec<u8> {
    let mut mesh_hdr = vec![0xffu8; MESH_HEADER_SIZE];
    let flags = 0x0111_0000u32;
    let campaign_flags = index as u32;
    mesh_hdr[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
    mesh_hdr[0x224..0x228].copy_from_slice(&campaign_flags.to_be_bytes());

    let payload = format!("plugin-payload-{index:04}").into_bytes();
    let tags: [(&[u8; 4], &[u8; 4], &[u8]); 2] =
        [(b"mesh", b"lvl1", &mesh_hdr), (b"stli", b"desc", &payload)];

    let header = SBMonoHeader {
        r#type: 1,
        version: 0,
        name: encode_c_string(&format!("Plugin {index:04}")),
        description: [0; 64],
        entry_tag_count: 1,
        tag_list_count: tags.len() as u16,
        checksum: ((index as i32) + 1).to_be_bytes(),
        flags: 1,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    };

    let entry = SBEntryTag {
        tag_id: FourCC(*b"lvl1"),
        reserved1: [0; 12],
        internal_name: encode_c_string(&format!("01 map {index:04}")),
        display_name: encode_c_string(&format!("Map {index:04}")),
        description: [0; 32],
    };

    let mut out = Vec::new();
    header.write(&mut out).unwrap();
    entry.write(&mut out).unwrap();

    let mut offset = SBMonoHeader::SIZE + SBEntryTag::SIZE + tags.len() * SBTagHeader::SIZE;
    for (group, id, data) in tags {
        SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 1,
            name: encode_c_string("tag"),
            tag_type: FourCC(*group),
            tag_id: FourCC(*id),
            tag_data_offset: offset as i32,
            tag_data_size: data.len() as i32,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        }
        .write(&mut out)
        .unwrap();
        offset += data.len();
    }
    for (_, _, data) in tags {
        out.extend_from_slice(data);
    }
    out
}

#[cfg(target_os = "linux")]
fn open_fd_count() -> usize {
    fs::read_dir("/proc/self/fd")
        .expect("read /proc/self/fd")
        .count()
}

#[test]
fn campaign_tags_handles_over_300_plugins_without_holding_fds() {
    const PLUGIN_COUNT: usize = 320;

    let temp = TempDir::new("many_plugins_fd");
    let plugins_dir = temp.0.join("plugins");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");

    for i in 0..PLUGIN_COUNT {
        let path = plugins_dir.join(format!("plugin_{i:04}"));
        fs::write(&path, synthetic_plugin(i)).expect("write synthetic plugin");
    }

    #[cfg(target_os = "linux")]
    let fds_before = open_fd_count();

    let tags = CampaignTags::open(&temp.0);
    assert_eq!(tags.plugins.len(), PLUGIN_COUNT);

    #[cfg(target_os = "linux")]
    {
        let fds_after_open = open_fd_count();
        assert!(
            fds_after_open <= fds_before + 32,
            "CampaignTags::open leaked file descriptors: before={fds_before}, after={fds_after_open}"
        );
    }

    for (i, plugin) in tags.plugins.iter().enumerate() {
        assert_eq!(plugin.name, format!("plugin_{i:04}"));
        assert_eq!(plugin.checksum, (i as i32) + 1);
        assert_eq!(plugin.entries.len(), 1);
        assert_eq!(plugin.entries[0].extra_flags, i as u32);
    }

    for i in [0, 1, 159, 255, 256, 319] {
        let search = tags.plugin_search(i);
        let data = search
            .get(FourCC(*b"stli"), FourCC(*b"desc"))
            .expect("read stli payload lazily");
        assert_eq!(data, format!("plugin-payload-{i:04}").into_bytes());

        let (links, _) = search
            .mesh_header(FourCC(*b"lvl1"))
            .expect("read mesh header lazily");
        assert_eq!(links.campaign_flags, i as u32);
    }

    #[cfg(target_os = "linux")]
    {
        let fds_after_reads = open_fd_count();
        assert!(
            fds_after_reads <= fds_before + 32,
            "lazy tag reads leaked file descriptors: before={fds_before}, after={fds_after_reads}"
        );
    }
}

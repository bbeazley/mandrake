use mandrake_common::M2Error;

use crate::header::{SBEntryTag, SBMonoHeader, SBTagHeader};

#[derive(Debug, Clone)]
pub struct MonolithTag {
    pub header: SBTagHeader,
    pub data: Vec<u8>,
}

pub(crate) fn checked_monolith_layout(
    entry_count: usize,
    tag_count: usize,
    payload_lens: impl IntoIterator<Item = usize>,
) -> Result<(usize, u32), M2Error> {
    let overflow = || M2Error::TagParse("archive size overflow".into());
    let entries_bytes = entry_count
        .checked_mul(SBEntryTag::SIZE)
        .ok_or_else(overflow)?;
    let directory = SBMonoHeader::SIZE
        .checked_add(entries_bytes)
        .ok_or_else(overflow)?;
    let tags_bytes = tag_count
        .checked_mul(SBTagHeader::SIZE)
        .ok_or_else(overflow)?;
    let data_start = directory.checked_add(tags_bytes).ok_or_else(overflow)?;
    let total = payload_lens
        .into_iter()
        .try_fold(data_start, |acc, len| acc.checked_add(len))
        .ok_or_else(overflow)?;
    let total_u32 = u32::try_from(total)
        .ok()
        .filter(|&t| t <= i32::MAX as u32)
        .ok_or_else(|| M2Error::TagParse(format!("archive too large: {total} bytes")))?;
    Ok((data_start, total_u32))
}

pub fn write_monolith(
    header: &SBMonoHeader,
    entries: &[SBEntryTag],
    tags: &[MonolithTag],
) -> Result<Vec<u8>, M2Error> {
    let count = |n: usize, what: &str| {
        u16::try_from(n).map_err(|_| M2Error::TagParse(format!("too many {what}: {n}")))
    };
    let entry_tag_count = count(entries.len(), "entry tags")?;
    let tag_list_count = count(tags.len(), "tags")?;
    let (data_start, total) =
        checked_monolith_layout(entries.len(), tags.len(), tags.iter().map(|t| t.data.len()))?;

    let mut out = Vec::with_capacity(total as usize);
    SBMonoHeader {
        entry_tag_count,
        tag_list_count,
        size: total,
        ..header.clone()
    }
    .write(&mut out)?;
    for entry in entries {
        entry.write(&mut out)?;
    }
    let mut offset = data_start;
    for tag in tags {
        SBTagHeader {
            tag_data_offset: offset as i32,
            tag_data_size: tag.data.len() as i32,
            signature: SBTagHeader::SIGNATURE,
            ..tag.header.clone()
        }
        .write(&mut out)?;
        offset += tag.data.len();
    }
    for tag in tags {
        out.extend_from_slice(&tag.data);
    }
    debug_assert_eq!(out.len(), total as usize);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TagArchive;
    use crate::header::encode_c_string;
    use mandrake_common::FourCC;

    fn tag(group: &[u8; 4], id: &[u8; 4], name: &str, data: &[u8]) -> MonolithTag {
        MonolithTag {
            header: SBTagHeader {
                identifier: 7,
                flags: 0,
                tag_type_idx: 1,
                name: encode_c_string(name),
                tag_type: FourCC::new(*group),
                tag_id: FourCC::new(*id),
                tag_data_offset: -1,
                tag_data_size: -1,
                user_data: 0x1234_5678,
                version: 5,
                destination: -1,
                owner_index: -1,
                signature: FourCC::new(*b"xxxx"),
            },
            data: data.to_vec(),
        }
    }

    #[test]
    fn written_archive_reads_back_with_the_same_tags() {
        let header = SBMonoHeader {
            r#type: 1,
            version: 0,
            name: encode_c_string("Test Plugin"),
            description: encode_c_string("written by mandrake-tag"),
            entry_tag_count: 99,
            tag_list_count: 99,
            checksum: [1, 2, 3, 4],
            flags: 1,
            size: 0,
            header_checksum: [5, 6, 7, 8],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_DNG2,
        };
        let entry = SBEntryTag {
            tag_id: FourCC::new(*b"85gs"),
            reserved1: [0; 12],
            internal_name: encode_c_string("61 gimble sandy"),
            display_name: encode_c_string("Gimble in the Wabe (Sandy)"),
            description: [0; 32],
        };
        let tags = vec![
            tag(b"mesh", b"85gs", "61 gimble sandy", b"mesh payload"),
            tag(b".256", b"85gs", "85 gimble sandy", &[0xab; 1000]),
            tag(b"prel", b"85gs", "empty", b""),
        ];
        let bytes = write_monolith(&header, std::slice::from_ref(&entry), &tags).unwrap();
        let len = bytes.len();
        let archive = TagArchive::from_bytes(bytes).unwrap();

        let h = archive.header();
        assert_eq!(h.entry_tag_count, 1);
        assert_eq!(h.tag_list_count, 3);
        assert_eq!(h.size as usize, len);
        assert_eq!(h.name_as_str(), "Test Plugin");
        assert_eq!(h.checksum, [1, 2, 3, 4]);
        assert_eq!(h.signature, SBMonoHeader::SIG_DNG2);
        assert_eq!(archive.entry_tags(), [entry]);

        assert_eq!(archive.tag_count(), tags.len());
        for (want, got) in tags.iter().zip(archive.list_tags()) {
            assert_eq!(got.tag_type, want.header.tag_type);
            assert_eq!(got.tag_id, want.header.tag_id);
            assert_eq!(got.name, want.header.name_as_str());
            assert_eq!(got.header.user_data, want.header.user_data);
            assert_eq!(got.header.version, want.header.version);
            assert_eq!(got.header.identifier, want.header.identifier);
            assert_eq!(got.header.signature, SBTagHeader::SIGNATURE);
            assert_eq!(archive.get_tag_data(got).unwrap(), want.data);
        }
    }

    #[test]
    fn checked_monolith_layout_rejects_overflow_and_oversized_archives() {
        assert!(checked_monolith_layout(usize::MAX, 0, []).is_err());
        assert!(checked_monolith_layout(0, usize::MAX, []).is_err());
        assert!(checked_monolith_layout(0, 2, [usize::MAX / 2, usize::MAX / 2, 2]).is_err());
        assert!(checked_monolith_layout(0, 1, [i32::MAX as usize]).is_err());

        let (data_start, total) = checked_monolith_layout(1, 2, [10, 20]).unwrap();
        assert_eq!(
            data_start,
            SBMonoHeader::SIZE + SBEntryTag::SIZE + 2 * SBTagHeader::SIZE
        );
        assert_eq!(total as usize, data_start + 30);
    }

    #[test]
    fn from_monolith_tags_builds_archive_without_reserializing() {
        let tags = vec![
            tag(b"text", b"t001", "first", b"hello world"),
            tag(b".256", b"c001", "empty", b""),
            tag(b"mesh", b"m001", "second", b"0123456789"),
        ];
        let archive = TagArchive::from_monolith_tags("local", tags.clone()).unwrap();
        assert_eq!(archive.tag_count(), 3);
        assert_eq!(archive.header().name_as_str(), "local");
        for want in &tags {
            let entry = archive
                .find_tag_by_id(want.header.tag_type, want.header.tag_id)
                .expect("tag present");
            assert_eq!(archive.get_tag_data(entry).unwrap(), want.data);
            assert_eq!(
                archive.read_tag_prefix(entry, 4).unwrap(),
                &want.data[..want.data.len().min(4)]
            );
        }
    }
}

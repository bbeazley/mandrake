use mandrake_common::FourCC;
use mandrake_m3_sim::m3_dir;
use mandrake_tag::MeshMapActions;
use mandrake_tag::m3::open_m3_tags;

#[test]
fn all_m3_meshes_parse_map_actions_including_types_21_and_22() {
    let dir = m3_dir();
    if !dir.join("tags/small.tag").is_file() {
        eprintln!(
            "Notice: Myth III data not found ({}), skipping",
            dir.display()
        );
        return;
    }
    let archive = open_m3_tags(&dir).expect("open Myth III tag archives");
    let meshes = archive.find_tags_by_type(FourCC(*b"mesh"));
    assert!(!meshes.is_empty(), "expected Myth III mesh tags");

    let mut type_21_count = 0usize;
    let mut type_22_count = 0usize;
    for entry in meshes {
        let bytes = archive
            .get_tag_data(entry)
            .unwrap_or_else(|e| panic!("read mesh {:?}: {e}", entry.tag_id));
        let actions = MeshMapActions::from_mesh_bytes(&bytes)
            .unwrap_or_else(|e| panic!("parse map actions for mesh {:?}: {e}", entry.tag_id));
        for action in &actions.actions {
            for param in &action.parameters {
                if param.kind == 21 {
                    type_21_count += 1;
                } else if param.kind == 22 {
                    type_22_count += 1;
                }
            }
        }
    }

    assert!(
        type_21_count > 0,
        "expected type 21 parameters in Myth III meshes"
    );
    assert!(
        type_22_count > 0,
        "expected type 22 parameters in Myth III meshes"
    );
}

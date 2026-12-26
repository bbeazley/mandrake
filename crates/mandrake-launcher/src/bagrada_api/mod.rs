pub mod http;
pub mod key_store;
pub mod launch_args;
pub mod types;
pub mod worker;
pub mod ws;

pub use http::{
    AccountApiError, AccountClient, DEFAULT_VERIFY_FALLBACK_URL, MAX_ACCOUNT_API_BYTES,
    ValidatedVerifyUrl, default_device_install_name, normalize_rank_server_base_url,
    validate_link_verify_url, verify_host_matches_rank_server,
};
pub use key_store::{
    DeviceKey, KEYS_SUBDIR, delete_device_key, has_device_key, key_dir, key_file_path,
    load_device_key, normalize_title_slug, save_device_key, validate_title_slug,
};
pub use launch_args::{
    MetaserverLaunchIntent, build_metaserver_host_args, build_metaserver_join_args,
    build_metaserver_launch_args, build_metaserver_room_args, sanitize_metaserver_game_arg,
};
pub use types::{
    ApiSession, ApprovedTitle, BAGRADA_PROTOCOL_VERSION, ClientMessage, DEFAULT_BAGRADA_API_TITLE,
    DEFAULT_BAGRADA_RANK_SERVER_BASE, LinkPollOutcome, LinkStart, MAX_CHAT_TEXT_CHARS,
    MAX_INBOUND_CHAT_CHARS, MAX_INBOUND_NAME_CHARS, MAX_OUTBOUND_WS_FRAME_BYTES, RoomListing,
    RoomMember, RoomMovePayload, RoomSnapshotPayload, ServerErrorPayload, ServerMessage,
    StatusGamePreview, StatusInstance, StatusPlayerPreview, StatusRoom, WelcomePayload,
    WelcomeRoom, bagrada_title_label, game_from_bagrada_title, is_bidi_control, sanitize_chat_text,
    sanitize_inbound_str,
};
pub use worker::{BagradaCommand, BagradaEvent, BagradaWorkerHandle, MAX_ROOM_MOVE_DELAY_SECS};
pub use ws::{
    CLOSE_NORMAL, MAX_WS_PAYLOAD_BYTES, ParsedWsUrl, WsClient, WsError, WsIncoming, base64_encode,
    encode_client_frame, parse_and_validate_ws_url, sha1_digest, websocket_accept_key,
};

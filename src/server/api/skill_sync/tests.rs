use super::*;

fn surface_at(base: &std::path::Path, cfg: serde_json::Value) -> Surface {
    Surface {
        skill: "s".into(),
        cfg: serde_json::from_value(cfg).unwrap(),
        base: base.to_path_buf(),
    }
}

#[test]
fn items_carry_companions_with_sizes() {
    let d = tempfile::tempdir().unwrap();
    let base = d.path();
    std::fs::create_dir(base.join(".extra")).unwrap();
    std::fs::write(base.join("b.m4a"), b"bb").unwrap();
    std::fs::write(base.join("a.MP3"), b"aaaa").unwrap();
    std::fs::write(base.join("a.lrc"), b"lyr").unwrap();
    std::fs::write(base.join("notes.txt"), b"x").unwrap();
    std::fs::write(base.join("b.m4a.part"), b"partial").unwrap();
    std::fs::write(base.join(".extra/b.k.json"), b"12345").unwrap();
    let s = surface_at(
        base,
        serde_json::json!({
            "dir": base.to_string_lossy(),
            "items": ["mp3", "m4a"],
            "subdirs": { "extra": ".extra" },
            "companions": [
                { "name": "text", "exts": ["txt", "lrc"] },
                { "name": "side", "exts": ["json"], "subdir": "extra", "suffix": ".k" }
            ]
        }),
    );
    let items = build_items(&s, listing::list);
    let out = serde_json::to_string(&items).unwrap();
    assert_eq!(
        out,
        r#"[{"name":"a.MP3","size":4,"text_size":3,"text":"a.lrc","side":null},{"name":"b.m4a","size":2,"text":null,"side_size":5,"side":"b.k.json"}]"#
    );
}

#[test]
fn scratch_files_are_not_changes() {
    use std::path::Path;
    for p in [
        "/x/song.m4a.part",
        "/x/song.f140.m4a.part-Frag3",
        "/x/.DS_Store",
        "/x/song.ytdl",
        "/x/state.json.tmp",
    ] {
        assert!(is_scratch(Path::new(p)), "{p}");
    }
    for p in ["/x/song.m4a", "/x/.extra/song.lrc", "/x/partial.mp3"] {
        assert!(!is_scratch(Path::new(p)), "{p}");
    }
}

#[tokio::test]
async fn file_streams_whole_and_in_order() {
    use futures_util::StreamExt;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("big.bin");
    let data: Vec<u8> = (0..(STREAM_CHUNK * 3 + 17)).map(|i| i as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let (file, meta) = open_file(&path).await.unwrap();
    assert_eq!(meta.len(), data.len() as u64);
    let mut got = Vec::new();
    let mut chunks = std::pin::pin!(file_chunks(file));
    while let Some(c) = chunks.next().await {
        got.extend_from_slice(&c.unwrap());
    }
    assert_eq!(got, data);
    assert!(open_file(d.path()).await.is_none(), "a dir is not a file");
}

/// A broken-off download goes on from where it stopped, and only of the very
/// file it began with: one changed since, or a part nobody named, is sent
/// whole, never glued to what the device holds.
#[tokio::test]
async fn the_rest_of_a_file_is_only_of_that_file() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("a.mp3");
    std::fs::write(&path, b"0123456789").unwrap();
    let ask = |range: Option<&str>, tag: Option<&str>| {
        let mut h = HeaderMap::new();
        if let Some(r) = range {
            h.insert(header::RANGE, r.parse().unwrap());
        }
        if let Some(t) = tag {
            h.insert(header::IF_RANGE, t.parse().unwrap());
        }
        h
    };
    let get = |h: HeaderMap| {
        let path = path.clone();
        async move {
            let r = serve(&path, "a.mp3", &h).await.unwrap();
            let head = |n| r.headers().get(n).map(|v| v.to_str().unwrap().to_string());
            let (status, tag) = (r.status().as_u16(), head(header::ETAG).unwrap());
            let (len, part) = (head(header::CONTENT_LENGTH).unwrap(), head(header::CONTENT_RANGE));
            let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            assert_eq!(len, body.len().to_string());
            (status, String::from_utf8(body.to_vec()).unwrap(), part, tag)
        }
    };
    let (status, body, part, tag) = get(ask(None, None)).await;
    assert_eq!((status, body.as_str(), part), (200, "0123456789", None));
    let (status, body, part, again) = get(ask(Some("bytes=4-"), Some(&tag))).await;
    assert_eq!((status, body.as_str()), (206, "456789"));
    assert_eq!((part.as_deref(), again), (Some("bytes 4-9/10"), tag.clone()));
    for (range, tag) in [
        (Some("bytes=4-"), None),
        (Some("bytes=10-"), Some(tag.as_str())),
        (Some("bytes=4-6"), Some(tag.as_str())),
        (Some("bytes=4-"), Some("\"a-1\"")),
    ] {
        let (status, body, ..) = get(ask(range, tag)).await;
        assert_eq!((status, body.as_str()), (200, "0123456789"), "{range:?} {tag:?}");
    }
    // The same length, written again.
    std::fs::write(&path, b"ABCDEFGHIJ").unwrap();
    let (status, body, _, new) = get(ask(Some("bytes=4-"), Some(&tag))).await;
    assert_eq!((status, body.as_str()), (200, "ABCDEFGHIJ"));
    assert_ne!(new, tag);
}

/// `/devices` lists the devices of the asker's account alone (the test
/// home: this Mac signed out, home itself): to the home account this Mac's
/// own machines, to another account its own phone; never a signed-out phone.
#[test]
fn the_device_list_is_the_askers_accounts() {
    use crate::state_fs::devices::{AccountRef, DeviceKind, PairedDevice};
    let row = |kind, account: Option<&str>| PairedDevice {
        id: "d".into(),
        kind: Some(kind),
        account: account.map(|id| AccountRef {
            id: id.into(),
            email: None,
            name: None,
            at: None,
        }),
        verified_account: account.map(str::to_string),
        ..PairedDevice::default()
    };
    let home = crate::account::data::DataAccount::Local;
    let friend = crate::account::data::DataAccount::Account("u-friend".into());
    let of = |d: &PairedDevice, asker| is_accounts(d, asker);
    assert!(of(&row(DeviceKind::Machine, None), &home), "this Mac's own machine");
    assert!(!of(&row(DeviceKind::Phone, Some("u-friend")), &home), "another account's phone");
    assert!(of(&row(DeviceKind::Phone, Some("u-friend")), &friend), "its own phone");
    assert!(!of(&row(DeviceKind::Machine, None), &friend), "the home account's machine");
    assert!(!of(&row(DeviceKind::Phone, None), &home), "a signed-out phone");
    assert!(!of(&row(DeviceKind::Phone, None), &friend), "a signed-out phone");
}

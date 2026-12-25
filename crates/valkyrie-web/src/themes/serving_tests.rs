//! A pack's files as served: only its own, whatever its folder links to.

use super::*;

#[test]
fn a_pack_serves_its_own_files_and_nothing_a_link_leads_to() {
    let dir = std::env::temp_dir().join(format!("valk-web-packs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let web = dir.join("neon/web");
    std::fs::create_dir_all(web.join("img")).unwrap();
    std::fs::write(web.join("index.js"), "neon").unwrap();
    std::fs::write(web.join("img/a.png"), "png").unwrap();
    std::fs::write(dir.join("secret.json"), "secret").unwrap();
    std::os::unix::fs::symlink(dir.join("secret.json"), web.join("out.json")).unwrap();
    std::os::unix::fs::symlink(&dir, web.join("up")).unwrap();
    std::os::unix::fs::symlink(web.join("index.js"), web.join("in.js")).unwrap();
    let get = |rest| file_in(&dir, key(), "neon", rest);
    assert_eq!(get("index.js").unwrap(), b"neon");
    assert_eq!(get("img/a.png").unwrap(), b"png");
    assert_eq!(get("in.js").unwrap(), b"neon", "a link that stays inside");
    for out in ["out.json", "up/secret.json", "../../secret.json", "gone.js"] {
        assert_eq!(get(out), None, "{out}");
    }
    assert_eq!(file_in(&dir, "guess", "neon", "index.js"), None);
    assert_eq!(file_in(&dir, key(), "gone", "index.js"), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

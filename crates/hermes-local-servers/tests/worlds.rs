//! Server worlds (zip import safety, dimensions, pending worlds), data packs and the icon.

use std::io::Write as _;
use std::path::Path;

use hermes_instance::Trash;
use hermes_instance::nbt::{Compound, NbtRoot, Tag, write_gzip};
use hermes_local_servers::worlds::{self, DatapackToggle, PendingWorld};
use hermes_local_servers::{LocalServerError, Properties};
use hermes_net::Hash;
use sha1::Digest;

fn level_dat(name: &str) -> Vec<u8> {
    let mut data = Compound::new();
    data.insert("LevelName", Tag::String(name.into()));
    data.insert("LastPlayed", Tag::Long(1_700_000_000_000));
    let mut root = Compound::new();
    root.insert("Data", Tag::Compound(data));
    write_gzip(&NbtRoot { name: String::new(), compound: root }).unwrap()
}

fn make_world(dir: &Path, folder: &str) {
    let w = dir.join(folder);
    std::fs::create_dir_all(w.join("region")).unwrap();
    std::fs::write(w.join("level.dat"), level_dat(folder)).unwrap();
    std::fs::write(w.join("region/r.0.0.mca"), vec![1u8; 2048]).unwrap();
}

fn zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (n, c) in entries {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(c).unwrap();
    }
    z.finish().unwrap();
}

fn pack(path: &Path) {
    zip_file(
        path,
        &[("pack.mcmeta", br#"{"pack":{"pack_format":61,"description":"Test pack"}}"#), ("data/x/a.json", b"{}")],
    );
}

#[test]
fn worlds_list_with_dimensions_and_active_level() {
    let tmp = tempfile::tempdir().unwrap();
    let s = tmp.path();
    make_world(s, "world");
    make_world(s, "world_nether");
    make_world(s, "world_the_end");
    make_world(s, "creative");
    std::fs::create_dir_all(s.join("plugins")).unwrap();
    let list = worlds::list_worlds(s).unwrap();
    assert_eq!(list.iter().map(|w| w.folder.as_str()).collect::<Vec<_>>(), ["world", "creative"]);
    assert!(list[0].active);
    assert_eq!(list[0].dimensions, ["world_nether", "world_the_end"]);
    assert!(list[0].total_size_bytes > list[0].info.size_bytes);

    worlds::set_active(s, "creative", false).unwrap();
    assert_eq!(worlds::active_level(s).unwrap(), "creative");
    assert!(matches!(worlds::set_active(s, "world", true), Err(LocalServerError::Running)));
    assert!(worlds::set_active(s, "missing", false).is_err());

    let trash = Trash::new(s.join(".trash"));
    let moved = worlds::delete_world(s, "world", &trash, false).unwrap();
    assert_eq!(moved.len(), 3, "dimension folders go with the world, into the trash");
    assert!(moved[0].join("level.dat").is_file());
}

#[test]
fn world_zip_import_is_zip_slip_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let server = tmp.path().join("srv");
    std::fs::create_dir_all(&server).unwrap();
    let ok = tmp.path().join("ok.zip");
    let ld = level_dat("Imported");
    zip_file(&ok, &[("My World/level.dat", &ld), ("My World/region/r.0.0.mca", b"x")]);
    let folder = worlds::import_zip(&server, &ok, false).unwrap();
    assert_eq!(folder, "My World");
    assert!(server.join("My World/level.dat").is_file());
    // Importing again never overwrites.
    assert_eq!(worlds::import_zip(&server, &ok, false).unwrap(), "My World (2)");

    let evil = tmp.path().join("evil.zip");
    zip_file(&evil, &[("w/level.dat", &ld), ("../../escape.txt", b"x")]);
    assert!(worlds::import_zip(&server, &evil, false).is_err());
    assert!(!tmp.path().join("escape.txt").exists());
    let abs = tmp.path().join("abs.zip");
    zip_file(&abs, &[("w/level.dat", &ld), ("/etc/passwd", b"x")]);
    assert!(worlds::import_zip(&server, &abs, false).is_err());
    assert!(matches!(worlds::import_zip(&server, &ok, true), Err(LocalServerError::Running)));

    let backups = worlds::backup_world(&server, "My World", 3, &|_, _| {}, &|| true).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(worlds::list_backups(&server, Some("My World")).len(), 1);
    let restored = worlds::restore_backup(&server, &backups[0], false).unwrap();
    assert!(server.join(restored).join("level.dat").is_file());
}

#[test]
fn pending_worlds_are_generated_only_when_activated() {
    let tmp = tempfile::tempdir().unwrap();
    let s = tmp.path();
    std::fs::write(s.join("server.properties"), "#comment\nlevel-name=world\nmotd=Hi\n").unwrap();
    worlds::create_world(
        s,
        PendingWorld {
            folder: "flatland".into(),
            seed: "42".into(),
            level_type: Some("minecraft:flat".into()),
            generate_structures: Some(false),
            feature_packs: vec!["trade_rebalance".into()],
        },
    )
    .unwrap();
    assert_eq!(worlds::active_level(s).unwrap(), "world", "creating does not activate");
    assert_eq!(worlds::pending_worlds(s).len(), 1);
    assert!(
        worlds::create_world(
            s,
            PendingWorld {
                folder: "flatland".into(),
                seed: String::new(),
                level_type: None,
                generate_structures: None,
                feature_packs: vec![]
            }
        )
        .is_err()
    );
    assert!(
        worlds::create_world(
            s,
            PendingWorld {
                folder: "x".into(),
                seed: String::new(),
                level_type: None,
                generate_structures: None,
                feature_packs: vec!["a,b".into()]
            }
        )
        .is_err()
    );

    worlds::set_active(s, "flatland", false).unwrap();
    let p = Properties::load(&s.join("server.properties")).unwrap();
    assert_eq!(p.get("level-name"), Some("flatland"));
    assert_eq!(p.get("level-seed"), Some("42"));
    assert_eq!(p.get("level-type"), Some("minecraft:flat"));
    assert_eq!(p.get("generate-structures"), Some("false"));
    assert_eq!(p.get("initial-enabled-packs"), Some("vanilla,trade_rebalance"));
    assert_eq!(p.get("motd"), Some("Hi"));
    assert!(std::fs::read_to_string(s.join("server.properties")).unwrap().starts_with("#comment\n"));
    assert!(worlds::pending_worlds(s).is_empty());
}

#[tokio::test]
async fn datapacks_library_toggles_and_running_installs() {
    let tmp = tempfile::tempdir().unwrap();
    let s = tmp.path().join("srv");
    let lib = tmp.path().join("datapacks");
    make_world(&s, "world");
    make_world(&s, "other");
    let zip = tmp.path().join("cool.zip");
    pack(&zip);
    let sha1 = hex::encode(sha1::Sha1::digest(std::fs::read(&zip).unwrap()));

    let bad = Hash::Sha1("0".repeat(40));
    assert!(matches!(
        worlds::install_datapack_zip(&s, &lib, &zip, Some(&bad), None, &["world".into()], false).await,
        Err(LocalServerError::ChecksumMismatch { .. })
    ));
    let done = worlds::install_datapack_zip(
        &s,
        &lib,
        &zip,
        Some(&Hash::Sha1(sha1)),
        None,
        &["world".into(), "other".into()],
        false,
    )
    .await
    .unwrap();
    assert_eq!(done.copies, 2);
    assert!(done.apply_commands.is_empty());
    assert_eq!(worlds::list_datapack_library(&lib).len(), 1);

    let packs = worlds::list_datapacks(&s, "world").unwrap();
    assert_eq!(packs.len(), 1);
    assert!(packs[0].enabled);
    assert_eq!(worlds::set_datapack_enabled(&s, "world", "cool.zip", false, false).unwrap(), DatapackToggle::Applied);
    assert!(!worlds::list_datapacks(&s, "world").unwrap()[0].enabled);
    assert_eq!(
        worlds::set_datapack_enabled(&s, "world", "cool.zip", true, true).unwrap(),
        DatapackToggle::SendCommand("datapack enable \"file/cool.zip\"".into())
    );
    assert!(worlds::set_datapack_enabled(&s, "world", "../x.zip", true, false).is_err());

    // Added while running: copied, disabled until the commands are sent.
    make_world(&s, "third");
    let r = worlds::add_library_packs_to_worlds(&s, &lib, &["cool.zip".into()], &["third".into()], true).unwrap();
    assert_eq!(r.apply_commands, ["reload".to_owned(), "datapack enable \"file/cool.zip\"".to_owned()]);
    assert!(matches!(
        worlds::remove_datapack(&s, "world", "cool.zip", &Trash::new(tmp.path().join("trash")), true),
        Err(LocalServerError::Running)
    ));
    worlds::remove_datapack(&s, "world", "cool.zip", &Trash::new(tmp.path().join("trash")), false).unwrap();
    assert!(worlds::list_datapacks(&s, "world").unwrap().is_empty());
}

#[test]
fn server_icon_is_converted_to_64px_png() {
    let tmp = tempfile::tempdir().unwrap();
    let img = image::RgbaImage::from_pixel(300, 200, image::Rgba([200, 10, 10, 255]));
    let mut jpg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).to_rgb8().write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
    hermes_local_servers::icon::set_icon(tmp.path(), jpg.get_ref()).unwrap();
    let out = image::load_from_memory(&std::fs::read(tmp.path().join("server-icon.png")).unwrap()).unwrap();
    assert_eq!((out.width(), out.height()), (64, 64));
    assert!(hermes_local_servers::icon::set_icon(tmp.path(), b"not an image").is_err());
    hermes_local_servers::icon::remove_icon(tmp.path()).unwrap();
    assert!(!tmp.path().join("server-icon.png").exists());
}

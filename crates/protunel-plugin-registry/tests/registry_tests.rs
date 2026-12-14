use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Write};

use minisign::KeyPair;
use protunel_plugin::{Feature, ImportSpec, Manifest, ManifestExecutables, ProtocolRange};
use protunel_plugin_registry::{
    check_listed_manifest, check_pin, install, is_revoked, public_key_id, select_version, sha256_hex, verify_index,
    verify_package, verify_installed_dir, Badge, Index, MemoryPinStore, PackageRef, PinDecision, PluginEntry, Publisher,
    RegistryError, Revoked, VersionEntry, verify_index_at,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn gen_keypair() -> KeyPair {
    KeyPair::generate_unencrypted_keypair().expect("generate minisign keypair")
}

fn sign_bytes(kp: &KeyPair, data: &[u8], trusted_comment: &str) -> String {
    minisign::sign(
        Some(&kp.pk),
        &kp.sk,
        Cursor::new(data),
        Some(trusted_comment),
        None,
    )
    .expect("sign data")
    .into_string()
}

fn sample_manifest(id: &str, version: &str) -> Manifest {
    Manifest {
        manifest_version: 1,
        id: id.to_string(),
        name: "OpenVPN".to_string(),
        version: version.to_string(),
        description: "OpenVPN plugin".to_string(),
        author: "protunel".to_string(),
        license: "GPL-3.0-only".to_string(),
        kind: None,
        homepage: Some("https://example.com/openvpn".to_string()),
        protocol: ProtocolRange::new(1, 1),
        executables: ManifestExecutables {
            linux_x86_64: Some("bin/protunel-vpn-openvpn".to_string()),
            windows_x86_64: Some("bin/protunel-vpn-openvpn.exe".to_string()),
            linux_aarch64: None,
            windows_aarch64: None,
        },
        parser: Some(ManifestExecutables {
            linux_x86_64: Some("bin/protunel-ovpn-parse".to_string()),
            windows_x86_64: None,
            linux_aarch64: None,
            windows_aarch64: None,
        }),
        features: vec![Feature::Ipv6, Feature::Parse],
        import: Some(ImportSpec {
            extensions: vec![".ovpn".to_string()],
            label: "OpenVPN profile".to_string(),
        }),
        config_fields: None,
        signing: None,
    }
}

struct PackageFixture {
    bytes: Vec<u8>,
    pkg_ref: PackageRef,
}

fn build_package(
    publisher_kp: &KeyPair,
    payload: &BTreeMap<String, Vec<u8>>,
    extra_unlisted: &[(&str, &[u8])],
    tamper_hash_for: Option<&str>,
    add_symlink: Option<(&str, &str)>,
) -> PackageFixture {
    let mut sums = String::new();
    for (path, data) in payload {
        let hash = if tamper_hash_for == Some(path.as_str()) {
            "0".repeat(64)
        } else {
            sha256_hex(data)
        };
        sums.push_str(&format!("{hash}  {path}\n"));
    }
    let sig = sign_bytes(publisher_kp, sums.as_bytes(), "ptplugin SHA256SUMS");

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for (path, data) in payload {
            writer.start_file(path, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        for (path, data) in extra_unlisted {
            writer.start_file(*path, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        if let Some((link_name, target)) = add_symlink {
            writer.add_symlink(link_name, target, opts).unwrap();
        }

        writer.start_file("SHA256SUMS", opts).unwrap();
        writer.write_all(sums.as_bytes()).unwrap();
        writer.start_file("SHA256SUMS.minisig", opts).unwrap();
        writer.write_all(sig.as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    let bytes = cursor.into_inner();
    let pkg_ref = PackageRef {
        url: "https://example.com/releases/openvpn-0.1.0.ptplugin".to_string(),
        sha256: sha256_hex(&bytes),
        size: bytes.len() as u64,
    };
    PackageFixture { bytes, pkg_ref }
}

fn default_payload(id: &str, version: &str) -> BTreeMap<String, Vec<u8>> {
    let manifest_json = serde_json::to_vec_pretty(&sample_manifest(id, version)).unwrap();
    let mut files = BTreeMap::new();
    files.insert("plugin.json".to_string(), manifest_json);
    files.insert(
        "bin/protunel-vpn-openvpn".to_string(),
        b"#!/bin/sh\necho vpn\n".to_vec(),
    );
    files.insert(
        "bin/protunel-ovpn-parse".to_string(),
        b"#!/bin/sh\necho parse\n".to_vec(),
    );
    files
}

fn sample_index(publisher_pubkey: &str, generated_at: &str) -> Index {
    let mut pkgs_v1 = BTreeMap::new();
    pkgs_v1.insert(
        "linux-x86_64".to_string(),
        PackageRef {
            url: "https://example.com/openvpn-0.1.0-linux-x86_64.ptplugin".to_string(),
            sha256: "a".repeat(64),
            size: 1024,
        },
    );

    let mut pkgs_v2 = BTreeMap::new();
    pkgs_v2.insert(
        "linux-x86_64".to_string(),
        PackageRef {
            url: "https://example.com/openvpn-0.2.0-linux-x86_64.ptplugin".to_string(),
            sha256: "b".repeat(64),
            size: 2048,
        },
    );

    let mut pkgs_v3 = BTreeMap::new();
    pkgs_v3.insert(
        "linux-x86_64".to_string(),
        PackageRef {
            url: "https://example.com/openvpn-0.3.0-linux-x86_64.ptplugin".to_string(),
            sha256: "c".repeat(64),
            size: 4096,
        },
    );

    Index {
        format: 1,
        generated_at: generated_at.to_string(),
        expires: "2099-01-01T00:00:00Z".to_string(),
        plugins: vec![PluginEntry {
            id: "openvpn".to_string(),
            name: "OpenVPN".to_string(),
            description: "Userspace OpenVPN plugin".to_string(),
            publisher: Publisher {
                name: "protunel".to_string(),
                url: Some("https://example.com".to_string()),
            },
            homepage: "https://example.com/openvpn".to_string(),
            license: "GPL-3.0-only".to_string(),
            badge: Badge::Official,
            publisher_key: publisher_pubkey.to_string(),
            versions: vec![
                VersionEntry {
                    version: "0.1.0".to_string(),
                    protocol: ProtocolRange::new(1, 1),
                    min_protunel: "0.10.0".to_string(),
                    release_notes: Some("Initial release".to_string()),
                    packages: pkgs_v1,
                    manifest: None,
                },
                VersionEntry {
                    version: "0.2.0".to_string(),
                    protocol: ProtocolRange::new(1, 2),
                    min_protunel: "0.12.0".to_string(),
                    release_notes: None,
                    packages: pkgs_v2,
                    manifest: None,
                },
                VersionEntry {
                    version: "0.3.0".to_string(),
                    protocol: ProtocolRange::new(2, 2),
                    min_protunel: "0.12.0".to_string(),
                    release_notes: None,
                    packages: pkgs_v3,
                    manifest: None,
                },
            ],
        }],
        revoked: vec![],
    }
}

#[test]
fn verify_good_index() {
    let reg_kp = gen_keypair();
    let pub_kp = gen_keypair();
    let idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T10:00:00Z");
    let raw = serde_json::to_vec(&idx).unwrap();
    let sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T10:00:00Z");

    let verified = verify_index(
        &raw,
        &sig,
        &reg_kp.pk.to_base64(),
        Some("2026-12-09T09:00:00Z"),
    )
    .expect("good index should verify");
    assert_eq!(verified, idx);

    // Same timestamp as last_seen is allowed (not a rollback).
    let same = verify_index(
        &raw,
        &sig,
        &reg_kp.pk.to_base64(),
        Some("2026-12-09T10:00:00Z"),
    )
    .expect("equal generatedAt should verify");
    assert_eq!(same, idx);
}

#[test]
fn reject_tampered_index_and_wrong_key_and_bad_comment() {
    let reg_kp = gen_keypair();
    let other_kp = gen_keypair();
    let pub_kp = gen_keypair();
    let idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T10:00:00Z");
    let mut raw = serde_json::to_vec(&idx).unwrap();
    let sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T10:00:00Z");

    // Wrong key
    let err = verify_index(&raw, &sig, &other_kp.pk.to_base64(), None).unwrap_err();
    assert!(matches!(err, RegistryError::BadSignature(_)));

    // Tampered trusted comment
    let bad_comment_sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T11:00:00Z");
    let err = verify_index(&raw, &bad_comment_sig, &reg_kp.pk.to_base64(), None).unwrap_err();
    assert!(matches!(err, RegistryError::BadSignature(_)));

    // Tampered payload
    raw.push(b' ');
    let err = verify_index(&raw, &sig, &reg_kp.pk.to_base64(), None).unwrap_err();
    assert!(matches!(err, RegistryError::BadSignature(_)));
}

#[test]
fn reject_index_rollback() {
    let reg_kp = gen_keypair();
    let pub_kp = gen_keypair();
    let idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T09:00:00Z");
    let raw = serde_json::to_vec(&idx).unwrap();
    let sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T09:00:00Z");

    let err = verify_index(
        &raw,
        &sig,
        &reg_kp.pk.to_base64(),
        Some("2026-12-09T10:00:00Z"),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RegistryError::Rollback { ref got, ref last_seen }
            if got == "2026-12-09T09:00:00Z" && last_seen == "2026-12-09T10:00:00Z"
    ));
}

#[test]
fn version_selection_by_min_protunel_protocol_and_revocation() {
    let pub_kp = gen_keypair();
    let mut idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T10:00:00Z");
    let entry = &idx.plugins[0];

    // App 0.12.2 on protocol 1..=1: 0.3.0 needs protocol 2, so 0.2.0 wins.
    let v = select_version(
        entry,
        "linux-x86_64",
        &semver::Version::parse("0.12.2").unwrap(),
        1..=1,
        &idx.revoked,
    )
    .unwrap();
    assert_eq!(v.version, "0.2.0");

    // App 0.11.0 on protocol 1..=1: 0.2.0 needs minProtunel 0.12.0, so 0.1.0 wins.
    let v = select_version(
        entry,
        "linux-x86_64",
        &semver::Version::parse("0.11.0").unwrap(),
        1..=1,
        &idx.revoked,
    )
    .unwrap();
    assert_eq!(v.version, "0.1.0");

    // App 0.12.2 supporting protocol 1..=2: 0.3.0 wins.
    let v = select_version(
        entry,
        "linux-x86_64",
        &semver::Version::parse("0.12.2").unwrap(),
        1..=2,
        &idx.revoked,
    )
    .unwrap();
    assert_eq!(v.version, "0.3.0");

    // Missing platform returns None.
    assert!(select_version(
        entry,
        "windows-aarch64",
        &semver::Version::parse("0.12.2").unwrap(),
        1..=2,
        &idx.revoked,
    )
    .is_none());

    // Revoke 0.2.0 and check both is_revoked and select_version.
    idx.revoked.push(Revoked {
        id: "openvpn".to_string(),
        version: "0.2.0".to_string(),
        reason: "critical bug".to_string(),
    });
    let rev = is_revoked(&idx, "openvpn", "0.2.0").expect("0.2.0 should be revoked");
    assert_eq!(rev.reason, "critical bug");
    assert!(is_revoked(&idx, "openvpn", "0.1.0").is_none());

    let v = select_version(
        &idx.plugins[0],
        "linux-x86_64",
        &semver::Version::parse("0.12.2").unwrap(),
        1..=1,
        &idx.revoked,
    )
    .unwrap();
    assert_eq!(v.version, "0.1.0");
}

#[test]
fn verify_good_package_and_install_atomically() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(&pub_kp, &payload, &[], None, None);

    let verified = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .expect("valid package should verify");
    assert_eq!(verified.manifest().id, "openvpn");
    assert_eq!(verified.manifest().version, "0.1.0");

    let tmp_plugins = tempfile::tempdir().unwrap();
    let installed_dir = install(&verified, tmp_plugins.path()).expect("install should succeed");
    assert_eq!(
        installed_dir,
        tmp_plugins.path().join("openvpn").join("0.1.0")
    );
    assert!(installed_dir.join("plugin.json").is_file());
    assert!(installed_dir.join("SHA256SUMS").is_file());
    assert!(installed_dir.join("SHA256SUMS.minisig").is_file());
    assert!(installed_dir.join("bin/protunel-vpn-openvpn").is_file());
    assert!(installed_dir.join("bin/protunel-ovpn-parse").is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exec_mode = fs::metadata(installed_dir.join("bin/protunel-vpn-openvpn"))
            .unwrap()
            .permissions()
            .mode();
        let parser_mode = fs::metadata(installed_dir.join("bin/protunel-ovpn-parse"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(exec_mode & 0o111, 0, "executable bit must be set");
        assert_ne!(parser_mode & 0o111, 0, "parser executable bit must be set");
    }

    // Refusal to overwrite existing version directory.
    let err = install(&verified, tmp_plugins.path()).unwrap_err();
    assert!(matches!(
        err,
        RegistryError::Io(ref io_err) if io_err.kind() == std::io::ErrorKind::AlreadyExists
    ));

    // Verify no leftover temp dirs exist.
    let entries: Vec<_> = fs::read_dir(tmp_plugins.path().join("openvpn"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["0.1.0".to_string()]);
    assert!(verify_installed_dir(&installed_dir, &pub_kp.pk.to_base64(), "openvpn", "0.1.0").is_ok());
    fs::write(installed_dir.join("bin/protunel-vpn-openvpn"), b"tampered").unwrap();
    assert!(verify_installed_dir(&installed_dir, &pub_kp.pk.to_base64(), "openvpn", "0.1.0").is_err());
}

#[test]
fn install_cleans_up_temp_dir_on_failure() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(&pub_kp, &payload, &[], None, None);
    let verified = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap();

    // Create a regular file where `plugins_dir/openvpn` would be created so
    // installation fails and leaves no `.tmp-*` artifacts behind.
    let tmp_plugins = tempfile::tempdir().unwrap();
    let blocking_file = tmp_plugins.path().join("openvpn");
    fs::write(&blocking_file, b"not a directory").unwrap();

    let err = install(&verified, tmp_plugins.path()).unwrap_err();
    assert!(matches!(err, RegistryError::Io(_)));

    let entries: Vec<_> = fs::read_dir(tmp_plugins.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["openvpn".to_string()]);
}

#[test]
fn reject_zip_with_parent_traversal_path() {
    let pub_kp = gen_keypair();
    let mut payload = default_payload("openvpn", "0.1.0");
    payload.insert("../escape.txt".to_string(), b"evil".to_vec());
    let fixture = build_package(&pub_kp, &payload, &[], None, None);

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(err, RegistryError::UnsafePath(ref p) if p == "../escape.txt"));
}

#[test]
fn reject_zip_with_symlink() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(
        &pub_kp,
        &payload,
        &[],
        None,
        Some(("bin/evil-link", "/etc/passwd")),
    );

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(err, RegistryError::Symlink(ref p) if p == "bin/evil-link"));
}

#[test]
fn reject_extra_unlisted_file_in_zip() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(&pub_kp, &payload, &[("extra.bin", b"surprise")], None, None);

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(err, RegistryError::Malformed(_)));
}

#[test]
fn reject_payload_hash_mismatch() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(
        &pub_kp,
        &payload,
        &[],
        Some("bin/protunel-vpn-openvpn"),
        None,
    );

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RegistryError::HashMismatch { ref subject, .. } if subject == "bin/protunel-vpn-openvpn"
    ));
}

#[test]
fn reject_manifest_id_mismatch() {
    let pub_kp = gen_keypair();
    let payload = default_payload("wrong-plugin", "0.1.0");
    let fixture = build_package(&pub_kp, &payload, &[], None, None);

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(err, RegistryError::ManifestMismatch(_)));
}

#[test]
fn reject_missing_executable_for_platform() {
    let pub_kp = gen_keypair();
    let mut payload = default_payload("openvpn", "0.1.0");
    payload.remove("bin/protunel-vpn-openvpn");
    let fixture = build_package(&pub_kp, &payload, &[], None, None);

    let err = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RegistryError::MissingExecutable { ref platform, .. } if platform == "linux-x86_64"
    ));
}

#[test]
fn pin_first_same_changed_and_other_registry() {
    let kp1 = gen_keypair();
    let kp2 = gen_keypair();
    let pk1 = kp1.pk.to_base64();
    let pk2 = kp2.pk.to_base64();
    let id1 = public_key_id(&pk1).unwrap();
    let id2 = public_key_id(&pk2).unwrap();

    let mut store = MemoryPinStore::new();

    // First install pins the key and registry.
    assert_eq!(
        check_pin(&mut store, "openvpn", &pk1, "official").unwrap(),
        PinDecision::Pinned
    );

    // Same key and same registry matches.
    assert_eq!(
        check_pin(&mut store, "openvpn", &pk1, "official").unwrap(),
        PinDecision::Matched
    );

    // Different key from the same registry fails and names both key IDs.
    let err = check_pin(&mut store, "openvpn", &pk2, "official").unwrap_err();
    assert!(matches!(
        err,
        RegistryError::KeyChanged {
            ref id,
            ref pinned_key_id,
            ref new_key_id,
        } if id == "openvpn" && pinned_key_id == &id1 && new_key_id == &id2
    ));
    let msg = err.to_string();
    assert!(msg.contains(&id1) && msg.contains(&id2));

    // Same or different key from another registry fails with OtherRegistry.
    let err = check_pin(&mut store, "openvpn", &pk1, "corp-private").unwrap_err();
    assert!(matches!(
        err,
        RegistryError::OtherRegistry {
            ref id,
            ref pinned_registry,
            ref requested_registry,
        } if id == "openvpn" && pinned_registry == "official" && requested_registry == "corp-private"
    ));
}

#[test]
fn expired_index_is_refused() {
    let reg_kp = gen_keypair();
    let pub_kp = gen_keypair();
    let mut idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T10:00:00Z");
    idx.expires = "2027-01-23T10:00:00Z".to_string();
    let raw = serde_json::to_vec(&idx).unwrap();
    let sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T10:00:00Z");
    let key = reg_kp.pk.to_base64();

    verify_index_at(&raw, &sig, &key, None, "2027-01-23T09:59:59Z").expect("before expiry");
    match verify_index_at(&raw, &sig, &key, None, "2027-01-23T10:00:00Z") {
        Err(RegistryError::Expired { expires }) => assert_eq!(expires, "2027-01-23T10:00:00Z"),
        other => panic!("expected Expired, got {other:?}"),
    }
}

#[test]
fn index_without_expires_is_refused() {
    let reg_kp = gen_keypair();
    let pub_kp = gen_keypair();
    let idx = sample_index(&pub_kp.pk.to_base64(), "2026-12-09T10:00:00Z");
    let mut value = serde_json::to_value(idx).unwrap();
    value.as_object_mut().unwrap().remove("expires");
    let raw = serde_json::to_vec(&value).unwrap();
    let sig = sign_bytes(&reg_kp, &raw, "protunel-plugins index 2026-12-09T10:00:00Z");
    let err = verify_index_at(&raw, &sig, &reg_kp.pk.to_base64(), None, "2026-12-09T10:00:01Z").unwrap_err();
    assert!(matches!(err, RegistryError::Malformed(message) if message.contains("required expires")));
}

#[test]
fn listed_manifest_must_match_the_package() {
    let pub_kp = gen_keypair();
    let payload = default_payload("openvpn", "0.1.0");
    let fixture = build_package(&pub_kp, &payload, &[], None, None);
    let verified = verify_package(
        &fixture.bytes,
        &fixture.pkg_ref,
        &pub_kp.pk.to_base64(),
        "openvpn",
        "0.1.0",
        "linux-x86_64",
    )
    .unwrap();
    let listed: serde_json::Value = serde_json::from_slice(&payload["plugin.json"]).unwrap();

    check_listed_manifest(None, &verified).expect("no listed manifest passes");
    check_listed_manifest(Some(&listed), &verified).expect("same manifest passes");

    let mut changed = listed.clone();
    changed["description"] = serde_json::Value::String("something else".into());
    assert!(matches!(
        check_listed_manifest(Some(&changed), &verified),
        Err(RegistryError::ManifestMismatch(_))
    ));
}

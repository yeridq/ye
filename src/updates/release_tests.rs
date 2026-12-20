use super::*;

#[test]
fn changelog_displays_only_the_requested_release_as_plain_text() {
    let mut manifest = serde_json::json!({"version":"999.0.0","sha256":"b".repeat(64)});
    let parse = |v: &serde_json::Value| parse_release(&serde_json::to_vec(v).unwrap()).unwrap();
    assert!(
        release_notes(Some(&parse(&manifest)), "available").contains("No release notes supplied")
    );
    manifest["changelog"] = serde_json::json!("\u{1b}[31mFresh changes\u{1b}[0m\nSecond line");
    let text = release_notes(Some(&parse(&manifest)), "available");
    assert!(text.contains("999.0.0") && text.contains("Fresh changes\nSecond line"));
    assert!(!text.contains('\u{1b}'));
    manifest["changelog"] = serde_json::json!("\u{202e}\u{1b}[0m ");
    assert!(
        release_notes(Some(&parse(&manifest)), "available").contains("No release notes supplied")
    );
    let bundled = release_notes(None, "Empty channel");
    let notes = include_str!("../../docs/RELEASE_NOTES.md").trim();
    assert_eq!(
        bundled,
        format!("Empty channel\nYe {VERSION} · bundled release notes\n{notes}")
    );
}

#[test]
fn release_notes_must_fit_after_json_escaping() {
    assert!(notes_fit_manifest(
        VERSION,
        include_str!("../../docs/RELEASE_NOTES.md")
    ));
    assert!(!notes_fit_manifest(VERSION, "\u{feff} \n"));
    assert!(!notes_fit_manifest(VERSION, &"\"".repeat(33_000)));
}

#[test]
fn managed_path_repairs_are_idempotent_and_preserve_unrelated_entries() {
    let output = manage::powershell()
        .unwrap()
        .arg(concat!(
            include_str!("user-path.ps1"),
            r#"
$folder = 'C:\My Tools\ye'
$raw = 'C:\Old;%YE_TEST_DIR%/ye/;;"c:\my tools\ye\";C:\Other'
$expected = 'C:\My Tools\ye;C:\Old;;C:\Other'
if ((Get-YeUpdatedPath $raw $folder preview) -cne $expected) { throw 'wrong preview' }
if ((Get-YeUpdatedPath $raw $folder repair) -cne $expected) { throw 'wrong repair' }
if ((Get-YeUpdatedPath $expected $folder repair) -cne $expected) { throw 'changed twice' }
if ((Get-YeUpdatedPath $raw $folder add) -cne $raw) { throw 'claimed existing folder' }
if ((Get-YeUpdatedPath $null $folder repair) -cne $folder) { throw 'missing user PATH' }
if ((Get-YeUpdatedPath $expected $folder remove) -cne 'C:\Old;;C:\Other') { throw 'removed unrelated folder' }
"#
        ))
        .env("YE_TEST_DIR", r"C:\My Tools")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn windows_signature_checks_do_not_inherit_module_overrides() {
    let cmd = manage::powershell().unwrap();
    assert!(
        cmd.get_envs()
            .any(|(name, value)| name.eq_ignore_ascii_case("PSModulePath") && value.is_none())
    );
}

#[test]
fn manual_checks_sort_stable_git_tags_numerically() {
    let oid = "a".repeat(40);
    let tags = format!(
        "{oid}\trefs/tags/v0.19.9\n{oid}\trefs/tags/v0.19.10\n{oid}\trefs/tags/v1.0.0-beta\n"
    );
    assert_eq!(latest_tag(&tags), Some("0.19.10"));
    assert_eq!(latest_tag("invalid\trefs/tags/v8.0.0"), None);
    assert_eq!(latest_tag(&format!("{oid}\trefs/heads/v8.0.0")), None);
}

#[test]
fn stable_releases_only_and_numeric_version_order() {
    assert!(version("1.10.0").unwrap() > version("1.9.99").unwrap());
    for bad in [
        "1.0",
        "0.2.0-rc1",
        "1.0.1.2",
        "+1.2.3",
        "1.02.0",
        "1.2.3/../a",
    ] {
        assert!(version(bad).is_err());
    }
    let manifest = |hash: &str| {
        serde_json::json!({"version":"1.2.3","sha256":hash,"commit":"abc"}).to_string()
    };
    for hash in ["".into(), "z".repeat(64), "a".repeat(63), "b".repeat(65)] {
        assert!(parse_release(manifest(&hash).as_bytes()).is_err());
    }
    assert!(parse_release(manifest(&"f".repeat(64)).as_bytes()).is_ok());
}

#[test]
fn only_the_previous_saved_official_feed_migrates() {
    assert_eq!(
        source(None, Some(PREVIOUS_FEED)).unwrap().as_str(),
        OFFICIAL_FEED
    );
    let custom = "https://updates.example.org/latest.json";
    assert_eq!(source(None, Some(custom)).unwrap().as_str(), custom);
    assert_eq!(
        source(Some(custom), Some(PREVIOUS_FEED)).unwrap().as_str(),
        custom
    );
    assert_eq!(
        source(Some(PREVIOUS_FEED), None).unwrap().as_str(),
        PREVIOUS_FEED
    );
}

#[test]
fn github_asset_is_bound_to_the_version_from_the_manifest() {
    let feed = source(
        Some("https://github.com/team/ye/releases/latest/download/latest.json"),
        None,
    )
    .unwrap();
    assert!(github_release(&feed));
    let download = asset(&feed, "1.2.3").unwrap();
    assert_eq!(
        download.as_str(),
        "https://github.com/team/ye/releases/download/v1.2.3/ye-1.2.3-windows-x64.exe"
    );
    assert!(github_release(&download));
    let custom = source(Some("https://updates.example.org/stable/latest.json"), None).unwrap();
    assert_eq!(
        asset(&custom, "1.2.3").unwrap().as_str(),
        "https://updates.example.org/stable/ye-1.2.3-windows-x64.exe"
    );
    for invalid in [
        "http://example.org/latest.json",
        "file:///latest.json",
        "https://user@example.org/latest.json",
        "https://example.org/latest.json?token=x",
        "https://example.org/latest.json#foo",
    ] {
        assert!(source(Some(invalid), None).is_err());
    }
    assert!(!github_release(
        &Url::parse("https://github.com.example.org/a/b/releases/latest/download/latest.json")
            .unwrap()
    ));
}

#[test]
fn only_an_empty_public_release_list_explains_a_missing_github_manifest() {
    let feed =
        Url::parse("https://github.com/team/ye/releases/latest/download/latest.json").unwrap();
    let missing = || anyhow::Error::new(ureq::Error::StatusCode(404)).context("Missing manifest");
    let probe = |body: &[u8]| {
        fetch(&feed, |url| {
            if url == &feed {
                return Err(missing());
            }
            assert_eq!(
                url.as_str(),
                "https://api.github.com/repos/team/ye/releases?per_page=1"
            );
            Ok(body.to_vec())
        })
    };
    assert!(probe(b"[]").unwrap().is_none());
    assert!(probe(br#"[{"tag_name":"v1.0.0"}]"#).is_err());
    assert!(probe(b"null").is_err());
    assert!(fetch(&feed, |_| Err(missing())).is_err());
    for url in [
        "https://github.com/team/ye/releases/download/v1.0.0/latest.json",
        "https://updates.example.org/releases/latest/download/latest.json",
        "https://github.com/team/ye/releases/latest/download/other.json",
    ] {
        let custom = Url::parse(url).unwrap();
        assert!(
            fetch(&custom, |request| {
                assert_eq!(*request, custom);
                Err(missing())
            })
            .is_err()
        );
    }
}

#[test]
fn valid_manifests_and_non_404_errors_do_not_probe_the_release_index() {
    let feed =
        Url::parse("https://github.com/team/ye/releases/latest/download/latest.json").unwrap();
    let check = |result: Result<Vec<u8>>| {
        let mut result = Some(result);
        fetch(&feed, |url| {
            assert_eq!(url, &feed);
            result.take().unwrap()
        })
    };
    let bytes = serde_json::to_vec(&serde_json::json!({"version":"1.2.3","sha256":"a".repeat(64)}))
        .unwrap();
    assert_eq!(check(Ok(bytes)).unwrap().unwrap().version, "1.2.3");
    assert!(check(Ok(b"[]".to_vec())).is_err());
    assert!(check(Err(ureq::Error::StatusCode(403).into())).is_err());
}

#[test]
fn bad_downloads_are_rejected_before_execution() {
    let feed = Url::parse("https://example.org/latest.json").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ye.exe");
    fs::write(&file, b"untrusted").unwrap();
    let release = Release {
        version: "1.2.3".into(),
        sha256: "0".repeat(64),
        changelog: None,
    };
    let err = verify_candidate(&file, &file, &release, &feed, |_| unreachable!()).unwrap_err();
    assert!(err.to_string().contains("SHA-256 mismatch"));
    #[cfg(windows)]
    {
        let release = Release {
            sha256: digest(&file).unwrap(),
            ..release
        };
        let err = verify_candidate(&file, &file, &release, &feed, |_| unreachable!()).unwrap_err();
        assert!(err.to_string().contains("trusted publisher"), "{err}");
    }
}

fn github_fixture(release: &Release, size: u64) -> serde_json::Value {
    let version = &release.version;
    serde_json::json!({
        "tag_name":format!("v{version}"),
        "draft":false,
        "prerelease":false,
        "assets":[{
            "name":"Ye-Setup.exe",
            "browser_download_url":format!("https://github.com/yeridq/ye/releases/download/v{version}/Ye-Setup.exe"),
            "digest":format!("sha256:{}", release.sha256),
            "state":"uploaded",
            "size":size
        }]
    })
}

#[test]
fn unsigned_updates_require_the_official_stable_asset_and_digest() {
    let release = Release {
        version: "1.0.1".into(),
        sha256: "a".repeat(64),
        changelog: None,
    };
    let feed = Url::parse(OFFICIAL_FEED).unwrap();
    let good = github_fixture(&release, 10);
    let verify = |value: &serde_json::Value| {
        verify_github_asset(&feed, &release, 10, |api| {
            assert_eq!(
                api.as_str(),
                "https://api.github.com/repos/yeridq/ye/releases/latest"
            );
            Ok(serde_json::to_vec(value)?)
        })
    };
    verify(&good).unwrap();
    let mut published = good.clone();
    published["body"] = "Release notes".into();
    let found = fetch(&feed, |url| {
        assert_eq!(url.as_str(), OFFICIAL_RELEASE);
        Ok(serde_json::to_vec(&published)?)
    })
    .unwrap()
    .unwrap();
    assert_eq!(found.changelog.as_deref(), Some("Release notes"));
    assert_eq!(found.sha256, release.sha256);
    assert_eq!(found.version, release.version);
    for (path, value) in [
        ("/tag_name", serde_json::json!("v1.0.0")),
        ("/prerelease", true.into()),
        ("/draft", true.into()),
        ("/assets/0/state", "pending".into()),
        ("/assets/0/name", "other.exe".into()),
        (
            "/assets/0/browser_download_url",
            "https://example.org/ye.exe".into(),
        ),
        ("/assets/0/size", 11.into()),
        ("/assets/0/digest", serde_json::Value::Null),
        (
            "/assets/0/digest",
            format!("sha256:{}", "b".repeat(64)).into(),
        ),
        ("/assets", serde_json::json!([])),
        (
            "/assets",
            serde_json::json!([good["assets"][0], good["assets"][0]]),
        ),
    ] {
        let mut invalid = good.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(verify(&invalid).is_err(), "{path}");
    }
    for other in [
        PREVIOUS_FEED,
        "https://github.com/yeridq/other/releases/latest/download/latest.json",
        "https://github.com/other/ye/releases/latest/download/latest.json",
        "https://github.com/yeridq/ye/releases/download/v1.0.1/latest.json",
        "https://github.com.example.org/yeridq/ye/releases/latest/download/latest.json",
    ] {
        let other = Url::parse(other).unwrap();
        assert!(verify_github_asset(&other, &release, 10, |_| unreachable!()).is_err());
    }
    assert!(verify_github_asset(&feed, &release, 10, |_| anyhow::bail!("offline")).is_err());
}

#[test]
#[cfg(windows)]
fn unsigned_download_is_checked_before_running_then_activated_and_reversible() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let current = dir.join("ye.exe");
    let newer = dir.join("incoming.exe");
    let fixture = dir.join("app.rs");
    fs::write(
        &fixture,
        r#"fn main() {
        let file = std::env::current_exe().unwrap().with_file_name("executed");
        std::fs::write(file, "ran").unwrap();
        println!("ye 999.0.0");
    }"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .arg(&fixture)
            .arg("-o")
            .arg(&newer)
            .status()
            .unwrap()
            .success()
    );
    fs::copy(env::current_exe().unwrap(), &current).unwrap();
    let old = Receipt {
        active: digest(&current).unwrap(),
        previous: String::new(),
    };
    storage::put_json(&dir.join("ye.install.json"), &old, false).unwrap();
    let feed = Url::parse(OFFICIAL_FEED).unwrap();
    let mut release = Release {
        version: "999.0.0".into(),
        sha256: digest(&newer).unwrap(),
        changelog: None,
    };
    let size = fs::metadata(&newer).unwrap().len();
    let run = |release: &Release, metadata: serde_json::Value| {
        apply_newer(
            dir,
            &old,
            &feed,
            release,
            |url, limit, out| {
                assert_eq!(url, &asset(&feed, &release.version)?);
                assert_eq!(limit, MAX_BINARY);
                io::copy(&mut fs::File::open(&newer)?, out)?;
                Ok(())
            },
            |url| {
                assert_eq!(url.as_str(), OFFICIAL_RELEASE);
                Ok(serde_json::to_vec(&metadata)?)
            },
        )
    };
    let mut mismatch = github_fixture(&release, size);
    mismatch["assets"][0]["digest"] = serde_json::Value::Null;
    let error = run(&release, mismatch).unwrap_err();
    assert!(error.to_string().contains("SHA-256"), "{error:#}");
    let untrusted = Url::parse("https://example.org/latest.json").unwrap();
    assert!(verify_candidate(&current, &newer, &release, &untrusted, |_| unreachable!()).is_err());
    let signed = PathBuf::from(env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    assert!(verify_candidate(&signed, &newer, &release, &feed, |_| unreachable!()).is_err());
    assert!(!dir.join("executed").exists());
    assert_eq!(receipt(dir).unwrap().active, old.active);
    release.version = "0.0.0".into();
    assert!(!run(&release, github_fixture(&release, size)).unwrap());
    release.version = "999.0.1".into();
    assert!(
        run(&release, github_fixture(&release, size))
            .unwrap_err()
            .to_string()
            .contains("version mismatch")
    );
    assert_eq!(receipt(dir).unwrap().active, old.active);
    release.version = "999.0.0".into();
    assert!(run(&release, github_fixture(&release, size)).unwrap());
    let installed = receipt(dir).unwrap();
    assert_eq!(installed.active, release.sha256);
    assert_eq!(installed.previous, old.active);
    activate(dir, None, &installed, installed.previous.clone()).unwrap();
    assert_eq!(receipt(dir).unwrap().active, old.active);
}

#[test]
fn portable_updates_cannot_manage_unverified_files() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let exe = dir.join("ye.exe");
    fs::write(&exe, b"portable").unwrap();
    assert!(!manage::has_receipt(dir).unwrap());
    assert!(set_automatic_in(dir, true, None).is_err());
    assert!(!dir.join(CHANNEL).exists());
    let record = Receipt {
        active: digest(&exe).unwrap(),
        previous: String::new(),
    };
    storage::put_json(&dir.join("ye.install.json"), &record, false).unwrap();
    set_automatic_in(dir, true, Some(OFFICIAL_FEED)).unwrap();
    assert!(channel(dir).unwrap().automatic);
    fs::write(&exe, b"changed").unwrap();
    assert!(set_automatic_in(dir, false, None).is_err());
    assert!(channel(dir).unwrap().automatic);
    fs::remove_file(dir.join("ye.install.json")).unwrap();
    assert!(manage::has_receipt(dir).is_err());
}

#[test]
fn legacy_receipts_are_readable_but_legacy_removers_cannot_match_new_receipts() {
    let old: Receipt = serde_json::from_str(r#"{"active":"abc","previous":"123"}"#).unwrap();
    let new = serde_json::to_value(&old).unwrap();
    assert!(new.get("active").is_none());
    assert_eq!(new["active_sha256"], "abc");
    assert_eq!(new["previous_sha256"], "123");
    assert_eq!(
        serde_json::from_value::<Receipt>(new).unwrap().previous,
        "123"
    );
}

#[test]
fn replacement_failure_preserves_both_installed_versions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let active = dir.join("ye.exe");
    let previous = dir.join("ye.previous.exe");
    fs::write(&active, b"current").unwrap();
    fs::write(&previous, b"old").unwrap();
    let old = Receipt {
        active: digest(&active).unwrap(),
        previous: digest(&previous).unwrap(),
    };
    storage::put_json(&dir.join("ye.install.json"), &old, false).unwrap();
    let incoming = dir.join("next");
    assert!(activate(dir, Some(&incoming), &old, String::new()).is_err());
    assert_eq!(receipt(dir).unwrap().active, old.active);
    fs::write(&incoming, b"new").unwrap();
    let hash = digest(&incoming).unwrap();
    activate(dir, Some(&incoming), &old, hash.clone()).unwrap();
    let updated = receipt(dir).unwrap();
    assert_eq!(updated.active, hash);
    assert_eq!(updated.previous, old.active);
    activate(dir, None, &updated, old.active.clone()).unwrap();
    assert_eq!(receipt(dir).unwrap().active, old.active);
    fs::write(&previous, b"changed").unwrap();
    assert!(receipt(dir).is_err());
}

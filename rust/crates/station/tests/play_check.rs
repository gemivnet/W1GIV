//! The check before keying opens the playback device, not only finds it in the list. A test binary of its own: it
//! puts stand-ins for PulseAudio's tools on PATH.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use w1giv_station::platform::{Platform, linux::LinuxPlatform, silent_wav, wav_data};

#[test]
fn play_check_opens_the_playback_device() {
    let bin = tempfile::tempdir().unwrap();
    let at = |name: &str| bin.path().join(name);
    let script = |name: &str, text: String| {
        std::fs::write(at(name), text).unwrap();
        std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(
        "pactl",
        "#!/bin/sh\necho '[{\"name\":\"radio_out\",\"description\":\"Radio out\"}]'\n".into(),
    );
    script(
        "paplay",
        format!(
            "#!/bin/sh\necho \"$1\" >> {}\n[ -e {} ] && {{ echo 'Stream error: busy' >&2; exit 1; }}\nexit 0\n",
            at("opened").display(),
            at("busy").display()
        ),
    );
    std::fs::write(at("picture.wav"), silent_wav()).unwrap();
    assert_eq!(wav_data(&silent_wav()).unwrap(), (8000, 44, 160));
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    // SAFETY: the only test in this binary, and no other thread is running yet.
    unsafe { std::env::set_var("PATH", path) };
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let p = LinuxPlatform::new();
        let wav = at("picture.wav").display().to_string();
        assert_eq!(p.play_check("radio", &wav).await.unwrap(), "");
        assert_eq!(
            std::fs::read_to_string(at("opened")).unwrap(),
            "--device=radio_out\n"
        );
        std::fs::write(at("busy"), "").unwrap();
        let why = p.play_check("radio", &wav).await.unwrap();
        assert!(
            why.contains("did not open: paplay: Stream error: busy"),
            "{why}"
        );
    });
}

use std::process::Command;

#[cfg(not(any(debug_assertions, feature = "dev-tools")))]
#[test]
fn release_host_rejects_development_commands_even_with_stats() {
    for flag in [
        "--dev-plugins",
        "--self-test",
        "--self-test-plugins",
        "--dump-frames",
        "--idle-seconds",
        "--spike-backdrop",
        "--cluster-spike",
        "--hit-test-spike",
        "--demo",
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_island"))
            .args(["--stats", flag])
            .output()
            .unwrap();
        assert!(!result.status.success(), "{flag}");
        assert_eq!(
            String::from_utf8_lossy(&result.stderr).trim(),
            "Error: usage: island [--stats]",
            "{flag}"
        );
    }
}

#[cfg(any(debug_assertions, feature = "dev-tools"))]
fn count(line: &str, field: &str) -> u64 {
    line.split_whitespace()
        .filter_map(|s| s.split_once('='))
        .find(|&(k, _)| k == field)
        .unwrap_or_else(|| panic!("missing {field} in {line}"))
        .1
        .parse()
        .unwrap()
}

#[cfg(any(debug_assertions, feature = "dev-tools"))]
#[test]
fn production_stage_draws_demo_views_restores_detached_activity_and_reaches_zero_frames() {
    let result = Command::new(env!("CARGO_BIN_EXE_island"))
        .arg("--self-test")
        .output()
        .expect("launch Island desktop self-test");
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut lines = stdout.lines();
    let mut previous = 0;
    for name in [
        "Compact",
        "Compact-Hover",
        "Segment-Hover-Slide",
        "On-Demand",
        "Migration",
        "Expanded-M",
        "Reduced-Motion",
        "Fade",
        "Pager-Playback",
        "Pager-Lyrics",
        "Pager-Queue",
        "Segment-Switch",
        "Numeric",
        "Timer-Absorbed",
        "Drag-Bridge",
        "Detached",
        "Detached-Expanded",
        "Expanded-L",
        "Peek",
        "Expanded-S",
        "Hidden",
        "Prominent-XL",
        "Restored",
        "Fused",
        "Minimal",
        "Minimal-Hover",
        "Overflow",
        "Desktop-Bridge",
        "Desktop-Fused",
        "Group-Move",
        "Three-Detached",
    ] {
        let line = lines
            .find(|line| {
                line.split_once(':')
                    .is_some_and(|(prefix, _)| prefix == name)
            })
            .unwrap_or_else(|| panic!("missing {name} in\n{stdout}"));
        if name == "Hidden" {
            assert!(line.contains("no visible Blob"));
            continue;
        }
        let frame = count(line, "frame");
        assert!(frame > previous, "{line}");
        previous = frame;
        let blobs = count(line, "blobs");
        let clusters = count(line, "clusters");
        assert!(count(line, "presents") > 0 && clusters >= 1 && blobs >= clusters);
        match name {
            "Compact" | "Compact-Hover" | "On-Demand" | "Timer-Absorbed" | "Fused" | "Minimal"
            | "Minimal-Hover" | "Overflow" => assert_eq!((clusters, blobs), (1, 1), "{line}"),
            "Migration" | "Expanded-M" | "Reduced-Motion" | "Segment-Switch" | "Pager-Playback"
            | "Pager-Lyrics" | "Pager-Queue" => {
                assert_eq!((clusters, blobs), (1, 2), "{line}")
            }
            "Detached" | "Peek" | "Restored" | "Desktop-Fused" | "Group-Move" => {
                assert_eq!((clusters, blobs), (2, 2), "{line}")
            }
            "Detached-Expanded" | "Expanded-S" | "Desktop-Bridge" => {
                assert_eq!((clusters, blobs), (2, 3), "{line}")
            }
            "Drag-Bridge" | "Prominent-XL" => assert_eq!((clusters, blobs), (1, 2), "{line}"),
            "Three-Detached" => assert_eq!((clusters, blobs), (4, 4), "{line}"),
            _ => {}
        }
    }
    let idle = lines
        .find(|s| s.starts_with("idle_ms="))
        .expect("self-test must report the idle observation");
    assert!(count(idle, "idle_ms") >= 1000, "{idle}");
    assert_eq!(
        count(idle, "frames_before"),
        count(idle, "frames_after"),
        "{idle}"
    );
    assert_eq!(count(idle, "delta"), 0, "{idle}");
    assert_eq!(count(idle, "present_delta"), 0, "{idle}");
}

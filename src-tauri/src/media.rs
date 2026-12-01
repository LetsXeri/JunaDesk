use crate::model::{Result, Wallpaper};
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::{NamedTempFile, TempDir};
use uuid::Uuid;

#[derive(Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.current_dir(std::env::temp_dir());
    command
}

pub fn binary(resources: &Path, name: &str) -> PathBuf {
    let filename = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let bundled = resources.join(&filename);
    if bundled.is_file() {
        return bundled;
    }
    #[cfg(debug_assertions)]
    {
        let local = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(&filename);
        if local.is_file() {
            return local;
        }
        return PathBuf::from(filename);
    }
    #[cfg(not(debug_assertions))]
    bundled
}

fn output(program: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Output> {
    run(command(program).args(args))
}

fn run(command: &mut Command) -> Result<Output> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| {
        format!(
            "{} konnte nicht gestartet werden: {error}",
            command.get_program().to_string_lossy()
        )
    })?;
    if output.status.success() {
        return Ok(output);
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(message
        .lines()
        .filter(|line| !line.trim().is_empty())
        .last()
        .unwrap_or("Die Mediendatei konnte nicht verarbeitet werden.")
        .into())
}

pub fn rendition(directory: &Path, fps: Option<u8>) -> PathBuf {
    directory.join(match fps {
        Some(15) => "video-15.mp4",
        Some(30) => "video-30.mp4",
        _ => "video.mp4",
    })
}

pub fn playback_rendition(directory: &Path, fps: Option<u8>, reverse_loop: bool) -> PathBuf {
    if !reverse_loop {
        return rendition(directory, fps);
    }
    directory.join(match fps {
        Some(15) => "reverse-loop-15.mp4",
        Some(30) => "reverse-loop-30.mp4",
        _ => "reverse-loop.mp4",
    })
}

fn encode(tools: &Tools, source: &Path, path: &Path, fps: Option<u8>) -> Result<()> {
    let mut filters = "scale=w='min(iw,3840)':h='min(ih,3840)':force_original_aspect_ratio=decrease:force_divisible_by=2".to_string();
    if let Some(fps) = fps {
        filters.push_str(&format!(",fps={fps}"));
    }
    let mut arguments: Vec<OsString> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-y",
        "-protocol_whitelist",
        "file",
        "-ignore_loop",
        "1",
        "-i",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if source.extension().and_then(OsStr::to_str) != Some("gif") {
        arguments.drain(7..9);
    }
    arguments.push(source.into());
    arguments.extend(
        [
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &filters,
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "20",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ]
        .into_iter()
        .map(OsString::from),
    );
    arguments.push(path.into());
    output(&tools.ffmpeg, arguments)?;
    inspect(tools, path, "mp4")?;
    Ok(())
}

fn inspect(tools: &Tools, source: &Path, extension: &str) -> Result<()> {
    let data = output(
        &tools.ffprobe,
        [
            OsStr::new("-v"),
            OsStr::new("error"),
            OsStr::new("-protocol_whitelist"),
            OsStr::new("file"),
            OsStr::new("-select_streams"),
            OsStr::new("V:0"),
            OsStr::new("-show_entries"),
            OsStr::new("stream=width,height:format=format_name"),
            OsStr::new("-of"),
            OsStr::new("json"),
            source.as_os_str(),
        ],
    )?;
    let info: serde_json::Value =
        serde_json::from_slice(&data.stdout).map_err(|e| e.to_string())?;
    let format = info["format"]["format_name"].as_str().unwrap_or_default();
    let stream = &info["streams"][0];
    if !format.split(',').any(|part| part == extension)
        || stream["width"].as_u64().unwrap_or_default() < 2
        || stream["height"].as_u64().unwrap_or_default() < 2
    {
        return Err("Die Datei enthält kein gültiges Video im gewählten Format.".into());
    }
    Ok(())
}

pub fn import(
    tools: &Tools,
    root: &Path,
    source: &Path,
    fps: Option<u8>,
) -> Result<(Wallpaper, TempDir)> {
    let extension = source
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "mp4" | "webm" | "gif") || !source.is_file() {
        return Err("Bitte eine MP4-, WebM- oder GIF-Datei auswählen.".into());
    }
    inspect(tools, source, &extension)?;
    let staging = tempfile::Builder::new()
        .prefix(".junadesk-import-")
        .tempdir_in(root)
        .map_err(|e| e.to_string())?;
    let directory = staging.path();
    let original = directory.join(format!("original.{extension}"));
    fs::copy(source, &original).map_err(|e| e.to_string())?;
    let video = rendition(directory, None);
    encode(tools, &original, &video, None)?;
    if fps.is_some() {
        encode(tools, &original, &rendition(directory, fps), fps)?;
    }
    output(
        &tools.ffmpeg,
        [
            OsStr::new("-hide_banner"),
            OsStr::new("-loglevel"),
            OsStr::new("error"),
            OsStr::new("-nostdin"),
            OsStr::new("-i"),
            video.as_os_str(),
            OsStr::new("-frames:v"),
            OsStr::new("1"),
            OsStr::new("-vf"),
            OsStr::new(
                "scale=w='min(iw,640)':h='min(ih,360)':force_original_aspect_ratio=decrease",
            ),
            directory.join("preview.jpg").as_os_str(),
        ],
    )?;
    let name = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .trim()
        .chars()
        .take(100)
        .collect::<String>();
    Ok((
        Wallpaper {
            id: Uuid::new_v4().to_string(),
            name: if name.is_empty() {
                "Wallpaper".into()
            } else {
                name
            },
            extension,
            reverse_loop: false,
            catalog_id: None,
        },
        staging,
    ))
}

pub fn prepare_limit(
    tools: &Tools,
    directory: &Path,
    wallpaper: &Wallpaper,
    fps: Option<u8>,
) -> Result<()> {
    let destination = rendition(directory, fps);
    if destination.is_file() {
        return Ok(());
    }
    let source = directory.join(format!("original.{}", wallpaper.extension));
    let file = NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    let path = file.into_temp_path();
    encode(tools, &source, &path, fps)?;
    path.persist(destination).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn prepare_playback(
    tools: &Tools,
    directory: &Path,
    wallpaper: &Wallpaper,
    fps: Option<u8>,
) -> Result<()> {
    prepare_limit(tools, directory, wallpaper, fps)?;
    if wallpaper.reverse_loop {
        prepare_reverse_loop(tools, directory, fps)?;
    }
    Ok(())
}

fn probe_stream_field(tools: &Tools, file: &Path, field: &str) -> Result<String> {
    let result = output(
        &tools.ffprobe,
        [
            OsStr::new("-v"),
            OsStr::new("error"),
            OsStr::new("-protocol_whitelist"),
            OsStr::new("file"),
            OsStr::new("-select_streams"),
            OsStr::new("v:0"),
            OsStr::new("-show_entries"),
            OsStr::new(field),
            OsStr::new("-of"),
            OsStr::new("csv=p=0"),
            file.as_os_str(),
        ],
    )?;
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

fn prepare_reverse_loop(tools: &Tools, directory: &Path, fps: Option<u8>) -> Result<()> {
    let destination = playback_rendition(directory, fps, true);
    if destination.is_file() {
        return Ok(());
    }
    let source = rendition(directory, fps);
    let rate = probe_stream_field(tools, &source, "stream=avg_frame_rate")?;
    let (numerator, denominator) = rate
        .split_once('/')
        .and_then(|(n, d)| Some((n.parse::<u32>().ok()?, d.parse::<u32>().ok()?)))
        .filter(|&(n, d)| n != 0 && d != 0)
        .ok_or("Die Bildrate des Videos konnte nicht ermittelt werden.")?;
    let seconds_per_frame = f64::from(denominator) / f64::from(numerator);
    let timescale = numerator.to_string();
    let mp4_timing = [
        "-movie_timescale",
        &timescale,
        "-video_track_timescale",
        &timescale,
    ];

    // The reverse filter buffers every decoded frame. Encode closed, short GOPs first
    // so reversing a long or high-resolution wallpaper has a bounded memory cost.
    const CHUNK_FRAMES: u32 = 16;
    const ENCODER: [&str; 15] = [
        "-an", "-sn", "-dn", "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt",
        "yuv420p", "-bf", "0", "-threads", "2",
    ];
    let staged = tempfile::Builder::new()
        .prefix(".junadesk-import-")
        .tempdir_in(directory.parent().ok_or("Der Wallpaper-Ordner fehlt.")?)
        .map_err(|error| error.to_string())?;
    let work = staged.path();
    let base = [
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-protocol_whitelist",
        "file",
    ];
    run(command(&tools.ffmpeg)
        .current_dir(work)
        .args(base)
        .arg("-i")
        .arg(&source)
        .args(["-map", "0:v:0", "-vf", &format!("fps={rate}")])
        .args(ENCODER)
        .args([
            "-g",
            &CHUNK_FRAMES.to_string(),
            "-sc_threshold",
            "0",
            "-f",
            "segment",
            "-segment_format_options",
            &format!("movie_timescale={timescale}:video_track_timescale={timescale}"),
            "-segment_time",
            &format!("{:.8}", f64::from(CHUNK_FRAMES) * seconds_per_frame),
            "-segment_time_delta",
            &format!("{:.8}", seconds_per_frame / 2.0),
            "-reset_timestamps",
            "1",
            "forward-%09d.mp4",
        ]))?;
    let mut forward = fs::read_dir(work)
        .map_err(|error| error.to_string())?
        .map(|entry| entry.map(|item| item.file_name()))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|error| error.to_string())?;
    forward.retain(|name| {
        name.to_str()
            .is_some_and(|name| name.starts_with("forward-"))
    });
    forward.sort_unstable();
    let last = forward
        .len()
        .checked_sub(1)
        .ok_or("Die Schleife enthält keine Videobilder.")?;
    let mut playlist = String::from("ffconcat version 1.0\n");
    for chunk in &forward {
        playlist.push_str(&format!("file '{}'\n", chunk.to_string_lossy()));
    }
    for (index, chunk) in forward.iter().enumerate().rev() {
        let mut filter = String::new();
        if index == 0 || index == last {
            let frames = probe_stream_field(tools, &work.join(chunk), "stream=nb_frames")?
                .parse::<usize>()
                .map_err(|_| "Die Anzahl der Videobilder fehlt.")?;
            let start = usize::from(index == 0);
            let end = frames.saturating_sub(usize::from(index == last));
            if start >= end {
                continue;
            }
            filter = format!("trim=start_frame={start}:end_frame={end},");
        }
        filter.push_str("reverse,setpts=PTS-STARTPTS");
        let reversed = format!("reversed-{index:09}.mp4");
        run(command(&tools.ffmpeg)
            .current_dir(work)
            .args(base)
            .arg("-i")
            .arg(chunk)
            .args(["-map", "0:v:0", "-vf", &filter, "-r", &rate])
            .args(ENCODER)
            .args(mp4_timing)
            .arg(&reversed))?;
        playlist.push_str(&format!("file '{reversed}'\n"));
    }

    fs::write(work.join("loop.ffconcat"), playlist).map_err(|error| error.to_string())?;
    let temporary = NamedTempFile::new_in(directory)
        .map_err(|error| error.to_string())?
        .into_temp_path();
    run(command(&tools.ffmpeg)
        .current_dir(work)
        .args(base)
        .args([
            "-f",
            "concat",
            "-safe",
            "1",
            "-i",
            "loop.ffconcat",
            "-map",
            "0:v:0",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .args(mp4_timing)
        .arg(&temporary))?;
    inspect(tools, &temporary, "mp4")?;
    temporary
        .persist(destination)
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires FFmpeg with libx264 and FFprobe"]
    fn reverse_loop_plays_frames_in_order_without_repeating_endpoints() {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        let tools = Tools {
            ffmpeg: binary(&resources, "ffmpeg"),
            ffprobe: binary(&resources, "ffprobe"),
        };
        let workspace = tempfile::tempdir().unwrap();
        for count in [1, 2, 3, 16, 17, 41] {
            let directory = workspace.path().join(count.to_string());
            fs::create_dir(&directory).unwrap();
            let clip = rendition(&directory, None);
            output(
                &tools.ffmpeg,
                [
                    OsStr::new("-v"),
                    OsStr::new("error"),
                    OsStr::new("-f"),
                    OsStr::new("lavfi"),
                    OsStr::new("-i"),
                    OsStr::new("color=black:s=32x32:r=30"),
                    OsStr::new("-vf"),
                    OsStr::new("geq=lum='16+4*N':cb=128:cr=128"),
                    OsStr::new("-frames:v"),
                    OsStr::new(&count.to_string()),
                    OsStr::new("-c:v"),
                    OsStr::new("libx264"),
                    clip.as_os_str(),
                ],
            )
            .unwrap();
            let shades = |file: &Path| {
                output(
                    &tools.ffmpeg,
                    [
                        OsStr::new("-v"),
                        OsStr::new("error"),
                        OsStr::new("-i"),
                        file.as_os_str(),
                        OsStr::new("-pix_fmt"),
                        OsStr::new("gray"),
                        OsStr::new("-fps_mode"),
                        OsStr::new("passthrough"),
                        OsStr::new("-f"),
                        OsStr::new("rawvideo"),
                        OsStr::new("-"),
                    ],
                )
                .unwrap()
                .stdout
                .chunks_exact(32 * 32)
                .map(|frame| frame[0])
                .collect::<Vec<_>>()
            };
            let assert_order = |fps| {
                let original = shades(&rendition(&directory, fps));
                let reversed = shades(&playback_rendition(&directory, fps, true));
                let expected = original.iter().chain(
                    original
                        .iter()
                        .rev()
                        .skip(1)
                        .take(original.len().saturating_sub(2)),
                );
                assert_eq!(
                    reversed.len(),
                    original.len() + original.len().saturating_sub(2)
                );
                assert!(
                    reversed
                        .iter()
                        .zip(expected)
                        .all(|(actual, expected)| actual.abs_diff(*expected) <= 2),
                    "wrong frame order for {count} frames at {fps:?}"
                );
            };
            let wallpaper = Wallpaper {
                id: String::new(),
                name: "Test".into(),
                extension: "mp4".into(),
                reverse_loop: true,
                catalog_id: None,
            };
            prepare_playback(&tools, &directory, &wallpaper, None).unwrap();
            assert_order(None);
            if count == 41 {
                fs::copy(&clip, directory.join("original.mp4")).unwrap();
                prepare_playback(&tools, &directory, &wallpaper, Some(15)).unwrap();
                assert_order(Some(15));
            }
        }
    }

    #[test]
    #[ignore = "requires FFmpeg with libx264 and FFprobe"]
    fn imports_supported_media_and_caches_limited_video() {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        let tools = Tools {
            ffmpeg: binary(&resources, "ffmpeg"),
            ffprobe: binary(&resources, "ffprobe"),
        };
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        for (extension, codec) in [("mp4", "libx264"), ("webm", "libvpx-vp9"), ("gif", "gif")] {
            let source = root.join(format!("Test & Übung.{extension}"));
            let mut arguments = vec![
                OsString::from("-v"),
                "error".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "testsrc2=size=96x64:rate=30:duration=1".into(),
                "-c:v".into(),
                codec.into(),
            ];
            arguments.push(source.as_os_str().into());
            // Release tools include VP9 decoding. The fixture avoids requiring a VP9 encoder.
            let result = output(&tools.ffmpeg, arguments);
            if extension == "webm" && result.is_err() {
                let fixture = include_bytes!("../testdata/test-vp9.webm");
                fs::write(&source, fixture).unwrap();
            } else {
                result.unwrap();
            }
            let (wallpaper, staging) = import(&tools, root, &source, Some(30)).unwrap();
            assert_eq!(wallpaper.extension, extension);
            assert_eq!(wallpaper.name, "Test & Übung");
            assert!(staging.path().join("preview.jpg").is_file());
            assert!(staging
                .path()
                .join(format!("original.{extension}"))
                .is_file());
            assert!(rendition(staging.path(), Some(30)).is_file());
            prepare_limit(&tools, staging.path(), &wallpaper, Some(15)).unwrap();
            let limited = rendition(staging.path(), Some(15));
            let data = output(
                &tools.ffprobe,
                [
                    OsStr::new("-v"),
                    OsStr::new("error"),
                    OsStr::new("-select_streams"),
                    OsStr::new("v:0"),
                    OsStr::new("-show_entries"),
                    OsStr::new("stream=avg_frame_rate"),
                    OsStr::new("-of"),
                    OsStr::new("csv=p=0"),
                    limited.as_os_str(),
                ],
            )
            .unwrap();
            assert_eq!(String::from_utf8_lossy(&data.stdout).trim(), "15/1");
        }
        let invalid = root.join("defekt.mp4");
        fs::write(&invalid, b"invalid").unwrap();
        assert!(import(&tools, root, &invalid, None).is_err());
    }
}

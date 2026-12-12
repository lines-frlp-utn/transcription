#!/usr/bin/env python3
"""Transcribe a wav with Whisper small and post the text to Discord."""

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request
import wave
from pathlib import Path

API = "https://discord.com/api/v10"
MODEL_NAME = "small"


def load_env(path: Path) -> None:
    if not path.is_file():
        return
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        os.environ.setdefault(key, value)


def posted_dir() -> Path:
    path = Path(os.environ.get("POSTED_DIR", Path.home() / "transcription" / "posted"))
    path.mkdir(parents=True, exist_ok=True)
    return path


def recordings_dir() -> Path:
    return Path(os.environ.get("RECORDINGS_DIR", Path.home() / "transcription" / "recordings"))


def marker_path(wav_name: str) -> Path:
    return posted_dir() / f"{wav_name}.posted"


def redact(text: str) -> str:
    token = os.environ.get("DISCORD_TOKEN", "")
    if token:
        text = text.replace(token, "[token]")
    return text


def discord_request(method: str, url: str, payload: dict | None = None) -> dict:
    token = os.environ["DISCORD_TOKEN"]
    data = None if payload is None else json.dumps(payload).encode()
    request = urllib.request.Request(
        url,
        data=data,
        headers={
            "Authorization": f"Bot {token}",
            "Content-Type": "application/json",
            "User-Agent": "transcription (0.1)",
        },
        method=method,
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            raw = response.read().decode()
    except urllib.error.HTTPError as err:
        detail = redact(err.read().decode(errors="replace")[:400])
        raise DiscordError(err.code, detail) from None
    return json.loads(raw) if raw else {}


class DiscordError(Exception):
    def __init__(self, code: int, detail: str) -> None:
        self.code = code
        super().__init__(f"Discord respondió {code}: {detail}")


def channel_label() -> str:
    channel_id = os.environ["DISCORD_TEXT_CHANNEL_ID"]
    body = discord_request("GET", f"{API}/channels/{channel_id}")
    name = body.get("name") or channel_id
    return f"#{name}"


def post_text(text: str) -> list[str]:
    channel_id = os.environ["DISCORD_TEXT_CHANNEL_ID"]
    ids = []
    for chunk in chunks(text.strip()):
        body = discord_request(
            "POST",
            f"{API}/channels/{channel_id}/messages",
            {"content": chunk},
        )
        ids.append(str(body.get("id", "")))
    return ids


def post_snapshot(text: str, filename: str) -> list[str]:
    if len(text) <= 2000:
        return post_text(text)
    return post_attachment(text, filename)


def post_attachment(text: str, filename: str) -> list[str]:
    boundary = "----TranscriptionBoundary7f3a"
    payload = json.dumps(
        {
            "content": "Transcripción de la reunión",
            "attachments": [{"id": 0, "filename": filename}],
        }
    ).encode()
    parts = [
        f"--{boundary}\r\n".encode(),
        b'Content-Disposition: form-data; name="payload_json"\r\n',
        b"Content-Type: application/json\r\n\r\n",
        payload,
        b"\r\n",
        f"--{boundary}\r\n".encode(),
        f'Content-Disposition: form-data; name="files[0]"; filename="{filename}"\r\n'.encode(),
        b"Content-Type: text/plain; charset=utf-8\r\n\r\n",
        text.encode(),
        b"\r\n",
        f"--{boundary}--\r\n".encode(),
    ]
    token = os.environ["DISCORD_TOKEN"]
    channel_id = os.environ["DISCORD_TEXT_CHANNEL_ID"]
    request = urllib.request.Request(
        f"{API}/channels/{channel_id}/messages",
        data=b"".join(parts),
        headers={
            "Authorization": f"Bot {token}",
            "Content-Type": f"multipart/form-data; boundary={boundary}",
            "User-Agent": "transcription (0.1)",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            body = json.loads(response.read().decode() or "{}")
    except urllib.error.HTTPError as err:
        detail = redact(err.read().decode(errors="replace")[:400])
        raise DiscordError(err.code, detail) from None
    return [str(body.get("id", ""))]


def chunks(text: str, limit: int = 2000):
    rest = text.strip()
    while rest:
        if len(rest) <= limit:
            yield rest
            return
        cut = rest.rfind("\n", 0, limit)
        if cut < 1:
            cut = rest.rfind(" ", 0, limit)
        if cut < 1:
            cut = limit
        yield rest[:cut].strip()
        rest = rest[cut:].strip()


def mark(wav_name: str, status: str, extra: str = "") -> None:
    marker_path(wav_name).write_text(status + ("\n" + extra if extra else "") + "\n")


def load_audio(path: Path):
    import numpy as np

    with wave.open(str(path)) as handle:
        sample_rate = handle.getframerate()
        pcm = np.frombuffer(handle.readframes(handle.getnframes()), dtype="<i2").astype(np.float32)
    pcm /= 32768.0
    step = max(sample_rate // 16000, 1)
    return np.ascontiguousarray(pcm[::step])


def tick_at(ranges, frame_index: int) -> int:
    left = frame_index
    for start, count in ranges:
        if left < count:
            return start + left
        left -= count
    if not ranges:
        return 0
    start, count = ranges[-1]
    return start + max(count - 1, 0)


def meeting_ms(ranges, seconds: float) -> int:
    return tick_at(ranges, int(float(seconds) * 50)) * 20


def publish_meeting(manifest_path: Path) -> None:
    from faster_whisper import WhisperModel

    payload = json.loads(manifest_path.read_text())
    speakers = payload.get("speakers") or []
    print(f"transcribiendo {manifest_path.name} hablantes={len(speakers)}", flush=True)
    lines = []
    model = WhisperModel(MODEL_NAME, device="cuda", compute_type="float16")
    try:
        for speaker in speakers:
            wav = manifest_path.parent / speaker["wav"]
            name = speaker.get("name") or "hablante"
            ranges = speaker.get("ranges") or []
            audio = load_audio(wav)
            segments, _info = model.transcribe(audio, language="es", vad_filter=True)
            for segment in segments:
                text = segment.text.strip()
                if text:
                    lines.append((meeting_ms(ranges, segment.start), name, text))
    finally:
        del model
    lines.sort(key=lambda item: item[0])
    merged = []
    for stamp, name, text in lines:
        if merged and merged[-1][1] == name and stamp - merged[-1][0] < 1200:
            merged[-1] = (merged[-1][0], name, f"{merged[-1][2]} {text}".strip())
        else:
            merged.append((stamp, name, text))
    text = "\n".join(f"{name}: {line}" for _, name, line in merged).strip()
    transcript = posted_dir() / f"{manifest_path.name}.txt"
    transcript.write_text(text + ("\n" if text else ""))
    if not text:
        mark(manifest_path.name, "vacio")
        print(f"sin texto en {manifest_path.name}", flush=True)
        return
    where = channel_label()
    ids = post_snapshot(text, manifest_path.with_suffix(".txt").name)
    mark(manifest_path.name, "publicado", " ".join(ids))
    print(f"publicado en {where}: {text}", flush=True)


def stable(path: Path, sizes: dict[str, int]) -> bool:
    size = path.stat().st_size
    previous = sizes.get(path.name)
    sizes[path.name] = size
    return previous == size and size > 44


def watch() -> None:
    directory = recordings_dir()
    print(f"mirando {directory}", flush=True)
    sizes: dict[str, int] = {}
    failures: dict[str, int] = {}
    while True:
        for manifest in sorted(directory.glob("reunion-*.json")):
            if marker_path(manifest.name).exists():
                continue
            if not stable(manifest, sizes):
                continue
            try:
                publish_meeting(manifest)
            except DiscordError as err:
                print(redact(str(err)), flush=True)
                if err.code in (401, 403):
                    raise SystemExit(1) from None
                failures[manifest.name] = failures.get(manifest.name, 0) + 1
            except Exception as err:
                failures[manifest.name] = failures.get(manifest.name, 0) + 1
                print(f"falló {manifest.name}: {redact(str(err))}", flush=True)
            if failures.get(manifest.name, 0) >= 2:
                mark(manifest.name, "falló")
                print(f"dejo {manifest.name} sin reintentar", flush=True)
        time.sleep(2)


def send(text: str, wav_name: str) -> None:
    where = channel_label()
    ids = post_text(text)
    if wav_name:
        mark(wav_name, "publicado", " ".join(ids))
        (posted_dir() / f"{wav_name}.txt").write_text(text.strip() + "\n")
    print(f"publicado en {where}: {text.strip()}", flush=True)


def main() -> None:
    load_env(Path(os.environ.get("ENV_FILE", Path.home() / ".config/transcription/discord.env")))
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="cmd", required=True)

    send_parser = sub.add_parser("send")
    send_parser.add_argument("--mark", default="")
    send_parser.add_argument("--text", default="")

    sub.add_parser("watch")

    once = sub.add_parser("once")
    once.add_argument("wav")

    args = parser.parse_args()
    if args.cmd == "watch":
        watch()
    elif args.cmd == "once":
        publish_meeting(Path(args.wav))
    else:
        text = args.text or sys.stdin.read()
        send(text, args.mark)


if __name__ == "__main__":
    main()

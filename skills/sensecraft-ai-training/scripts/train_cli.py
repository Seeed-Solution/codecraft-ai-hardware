#!/usr/bin/env python3
"""SenseCraft AI training CLI for agents. Stdlib only. Credentials never printed."""

from __future__ import annotations

import argparse
import json
import mimetypes
import os
import sys
import time
import uuid
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

DEFAULT_AUTH_BASE = "https://sensecraft-auth.seeed.cc/authapi/"
DEFAULT_TRAIN_API = "https://sensecraft-train-api.seeed.cc/"
DEFAULT_APPID = "131"
# Same OAuth client as sensecraft-cli (browser Device Flow; no password in chat)
OAUTH_CLIENT_ID = "sensecraft-cli"
DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code"
CONFIG_DIR = Path(
    os.environ.get(
        "SENSECRAFT_AI_TRAINING_CONFIG",
        Path.home() / ".config" / "sensecraft-ai-training",
    )
)
CRED_FILE = CONFIG_DIR / "credentials.json"
PENDING_DEVICE_FILE = CONFIG_DIR / "pending_device.json"

# Console-aligned device / framework ids
DEVICE_TYPES = {
    "grove-vision-ai-v2": 36,
    "a1102": 41,
    "watcher": 37,
    "xiao-esp32s3-sense": 32,
    "recamera": 40,
    "recamera-pro": 53,
}
FRAMEWORK = {
    "classification-browser": 1,  # TFJS in browser then convert_by_json
    "detection-quick": 3,
    "detection-images": 5,
    "auto-label": 6,
    "audio": 7,
    "classification-recamera": 11,  # backend train via create_task v2
}

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".bmp", ".webp", ".gif"}


def _die(msg: str, code: int = 1) -> None:
    print(json.dumps({"ok": False, "error": msg}, ensure_ascii=False), file=sys.stderr)
    raise SystemExit(code)


def _print(obj: Any) -> None:
    print(json.dumps(obj, ensure_ascii=False, indent=2))


def _join(base: str, path: str) -> str:
    return base.rstrip("/") + "/" + path.lstrip("/")


def _load_creds() -> Dict[str, Any]:
    if not CRED_FILE.is_file():
        _die(
            f"missing credentials at {CRED_FILE}; run: "
            "python3 scripts/train_cli.py auth init --no-wait  "
            "(same browser Device Flow as sensecraft-cli; do not ask for password)"
        )
    data = json.loads(CRED_FILE.read_text(encoding="utf-8"))
    if not data.get("token") or not data.get("user_id"):
        _die("credentials incomplete: need token and user_id")
    data.setdefault("auth_base", DEFAULT_AUTH_BASE)
    data.setdefault("train_api", DEFAULT_TRAIN_API)
    data.setdefault("appid", DEFAULT_APPID)
    return data


def _save_creds(data: Dict[str, Any]) -> None:
    CONFIG_DIR.mkdir(parents=True, exist_ok=True)
    CRED_FILE.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    try:
        os.chmod(CRED_FILE, 0o600)
    except OSError:
        pass


def _request(
    method: str,
    url: str,
    *,
    headers: Optional[Dict[str, str]] = None,
    data: Optional[bytes] = None,
    timeout: int = 60,
) -> Dict[str, Any]:
    hdrs = {"Accept": "application/json"}
    if headers:
        hdrs.update(headers)
    req = Request(url, data=data, headers=hdrs, method=method.upper())
    try:
        with urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            if not raw:
                return {"code": 0, "data": None, "msg": ""}
            return json.loads(raw)
    except HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(body)
        except json.JSONDecodeError:
            parsed = {"code": e.code, "msg": body[:500], "data": None}
        if "code" not in parsed:
            parsed = {"code": e.code, "msg": parsed, "data": None}
        return parsed
    except URLError as e:
        _die(f"network error: {e}")


def _auth_headers(creds: Dict[str, Any]) -> Dict[str, str]:
    return {"Authorization": str(creds["token"])}


def _maybe_refresh(creds: Dict[str, Any]) -> Dict[str, Any]:
    """Refresh access token when refresh_token is present. Silent no-op if missing."""
    refresh = creds.get("refresh_token")
    if not refresh:
        return creds
    auth_base = creds.get("auth_base") or DEFAULT_AUTH_BASE
    appid = creds.get("appid") or DEFAULT_APPID
    url = _join(auth_base, "api/v1/auth/refreshToken") + "?" + urlencode(
        {"refreshToken": refresh, "appid": appid}
    )
    body = _request("GET", url, timeout=30)
    code = body.get("code")
    if code not in (0, "0"):
        return creds
    data = body.get("data") or {}
    token = data.get("token")
    if not token:
        return creds
    creds["token"] = token
    if data.get("refresh_token"):
        creds["refresh_token"] = data["refresh_token"]
    if data.get("user_id") is not None:
        creds["user_id"] = str(data["user_id"])
    _save_creds(creds)
    return creds


def _multipart(fields: List[Tuple[str, Any]], files: Optional[List[Tuple[str, str, bytes, str]]] = None) -> Tuple[bytes, str]:
    boundary = f"----SenseCraftForm{uuid.uuid4().hex}"
    chunks: List[bytes] = []
    for name, value in fields:
        chunks.append(f"--{boundary}\r\n".encode())
        chunks.append(
            f'Content-Disposition: form-data; name="{name}"\r\n\r\n'.encode()
        )
        chunks.append(str(value).encode("utf-8"))
        chunks.append(b"\r\n")
    for name, filename, content, content_type in files or []:
        chunks.append(f"--{boundary}\r\n".encode())
        chunks.append(
            (
                f'Content-Disposition: form-data; name="{name}"; '
                f'filename="{filename}"\r\n'
                f"Content-Type: {content_type}\r\n\r\n"
            ).encode()
        )
        chunks.append(content)
        chunks.append(b"\r\n")
    chunks.append(f"--{boundary}--\r\n".encode())
    return b"".join(chunks), f"multipart/form-data; boundary={boundary}"


def _resolve_device(value: str) -> int:
    key = value.strip().lower()
    if key.isdigit():
        return int(key)
    if key in DEVICE_TYPES:
        return DEVICE_TYPES[key]
    _die(f"unknown device {value!r}; use id or one of {sorted(DEVICE_TYPES)}")


def _resolve_framework(value: str) -> int:
    key = value.strip().lower()
    if key.isdigit():
        return int(key)
    if key in FRAMEWORK:
        return FRAMEWORK[key]
    _die(f"unknown framework {value!r}; use id or one of {sorted(FRAMEWORK)}")


def _oauth_post(url: str, payload: Dict[str, Any]) -> Dict[str, Any]:
    raw = json.dumps(payload).encode("utf-8")
    req = Request(
        url,
        data=raw,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
        method="POST",
    )
    try:
        with urlopen(req, timeout=30) as resp:
            return json.loads(resp.read().decode("utf-8", errors="replace"))
    except HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(body)
        except json.JSONDecodeError:
            parsed = {"error": "http_error", "error_description": body[:500]}
        parsed.setdefault("http_status", e.code)
        return parsed
    except URLError as e:
        _die(f"network error: {e}")


def _resolve_user_profile(auth_base: str, token: str) -> Dict[str, Any]:
    url = _join(auth_base, "api/v1/user/getUserOrgInfo")
    resp = _request("GET", url, headers={"Authorization": token}, timeout=30)
    if resp.get("code") not in (0, "0"):
        _die(f"getUserOrgInfo failed: {resp.get('code')} {resp.get('msg')}")
    return resp.get("data") or {}


def cmd_auth_init(args: argparse.Namespace) -> None:
    """Browser Device Flow (same client_id as sensecraft-cli). Never asks for password."""
    auth_base = args.auth_base or DEFAULT_AUTH_BASE
    train_api = args.train_api or DEFAULT_TRAIN_API
    appid = args.appid or DEFAULT_APPID

    if args.no_wait and args.device_code:
        _die("use either --no-wait or --device-code, not both")
    if not args.no_wait and not args.device_code:
        _die(
            "auth init requires --no-wait or --device-code "
            "(same split flow as sensecraft-cli auth init)"
        )

    if args.no_wait:
        url = _join(auth_base, "api/v1/auth/oauth/device")
        resp = _oauth_post(url, {"client_id": OAUTH_CLIENT_ID})
        if resp.get("error"):
            _die(f"device auth failed: {resp.get('error')} {resp.get('error_description')}")
        device_code = resp.get("device_code")
        user_code = resp.get("user_code")
        verification_url = (
            resp.get("verification_uri_complete")
            or resp.get("verification_url")
            or resp.get("verification_uri")
        )
        if verification_url and "user_code=" not in str(verification_url) and user_code:
            verification_url = f"{verification_url}?user_code={user_code}"
        if not device_code or not verification_url:
            _die("device auth response missing device_code/verification_url")
        pending = {
            "device_code": device_code,
            "user_code": user_code,
            "verification_url": verification_url,
            "expires_in": resp.get("expires_in"),
            "auth_base": auth_base,
            "train_api": train_api,
            "appid": str(appid),
            "created_at": int(time.time()),
        }
        CONFIG_DIR.mkdir(parents=True, exist_ok=True)
        PENDING_DEVICE_FILE.write_text(json.dumps(pending, indent=2) + "\n", encoding="utf-8")
        try:
            os.chmod(PENDING_DEVICE_FILE, 0o600)
        except OSError:
            pass
        _print(
            {
                "ok": True,
                "verification_url": verification_url,
                "user_code": user_code,
                "device_code": device_code,
                "expires_in": resp.get("expires_in"),
                "hint": (
                    "Show verification_url to the user unchanged and end this turn. "
                    "After they authorize in the browser, run: "
                    f"python3 scripts/train_cli.py auth init --device-code {device_code}"
                ),
            }
        )
        return

    # --device-code: poll until authorized, then store train JWT (not Access Key)
    device_code = args.device_code
    pending: Dict[str, Any] = {}
    if PENDING_DEVICE_FILE.is_file():
        try:
            pending = json.loads(PENDING_DEVICE_FILE.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            pending = {}
    auth_base = pending.get("auth_base") or auth_base
    train_api = pending.get("train_api") or train_api
    appid = pending.get("appid") or appid

    token_url = _join(auth_base, "api/v1/auth/oauth/device/token")
    deadline = time.time() + float(args.timeout)
    interval = max(2.0, float(args.interval))
    access_token = None
    refresh_token = None
    while time.time() < deadline:
        resp = _oauth_post(
            token_url,
            {
                "grant_type": DEVICE_GRANT,
                "device_code": device_code,
                "client_id": OAUTH_CLIENT_ID,
            },
        )
        err = resp.get("error")
        if err in (None, ""):
            access_token = (
                resp.get("access_token")
                or resp.get("token")
                or ((resp.get("data") or {}).get("token") if isinstance(resp.get("data"), dict) else None)
            )
            refresh_token = (
                resp.get("refresh_token")
                or ((resp.get("data") or {}).get("refresh_token") if isinstance(resp.get("data"), dict) else None)
            )
            if access_token:
                break
            _die(f"token response missing access_token: keys={sorted(resp.keys())}")
        if err in ("authorization_pending", "slow_down"):
            if err == "slow_down":
                interval = min(interval + 2.0, 15.0)
            time.sleep(interval)
            continue
        if err in ("expired_token", "access_denied"):
            _die(f"device authorization failed: {err} {resp.get('error_description')}")
        _die(f"device token error: {err} {resp.get('error_description')}")
    else:
        _die("timed out waiting for browser authorization")

    profile = _resolve_user_profile(auth_base, access_token)
    user_id = profile.get("user_id") or profile.get("userId")
    if user_id is None:
        # fallback: some envelopes nest under account
        user_id = (profile.get("user") or {}).get("user_id") if isinstance(profile.get("user"), dict) else None
    if user_id is None:
        _die("authorized but getUserOrgInfo did not return user_id")

    creds = {
        "token": access_token,
        "refresh_token": refresh_token,
        "user_id": str(user_id),
        "account": profile.get("account") or profile.get("email") or profile.get("nick_name"),
        "org_id": profile.get("org_id") or profile.get("orgId"),
        "auth_base": auth_base,
        "train_api": train_api,
        "appid": str(appid),
        "auth_method": "oauth_device",
        "client_id": OAUTH_CLIENT_ID,
    }
    _save_creds(creds)
    if PENDING_DEVICE_FILE.is_file():
        try:
            PENDING_DEVICE_FILE.unlink()
        except OSError:
            pass
    _print(
        {
            "ok": True,
            "user_id": creds["user_id"],
            "account": creds.get("account"),
            "org_id": creds.get("org_id"),
            "cred_file": str(CRED_FILE),
            "auth_method": "oauth_device",
            "note": "Browser Device Flow complete. Password was never requested.",
        }
    )


def cmd_auth_status(_: argparse.Namespace) -> None:
    creds = _load_creds()
    creds = _maybe_refresh(creds)
    auth_base = creds.get("auth_base") or DEFAULT_AUTH_BASE
    url = _join(auth_base, "api/v1/user/getUserOrgInfo")
    resp = _request("GET", url, headers=_auth_headers(creds), timeout=30)
    ok = resp.get("code") in (0, "0")
    data = resp.get("data") or {}
    _print(
        {
            "ok": ok,
            "user_id": creds.get("user_id"),
            "account": creds.get("account") or data.get("account"),
            "org_id": data.get("org_id") or data.get("orgId"),
            "train_api": creds.get("train_api"),
            "cred_file": str(CRED_FILE),
            "auth_code": resp.get("code"),
            "auth_msg": resp.get("msg"),
        }
    )
    if not ok:
        raise SystemExit(1)


def cmd_auth_logout(_: argparse.Namespace) -> None:
    if CRED_FILE.is_file():
        CRED_FILE.unlink()
    _print({"ok": True, "removed": str(CRED_FILE)})


def _train_get(creds: Dict[str, Any], path: str, params: Dict[str, Any]) -> Dict[str, Any]:
    train_api = creds.get("train_api") or DEFAULT_TRAIN_API
    q = dict(params)
    q.setdefault("appid", creds.get("appid") or DEFAULT_APPID)
    url = _join(train_api, path) + "?" + urlencode(q, doseq=True)
    resp = _request("GET", url, headers=_auth_headers(creds), timeout=60)
    if resp.get("code") not in (0, "0"):
        # one refresh retry on auth failure
        creds2 = _maybe_refresh(creds)
        if creds2.get("token") != creds.get("token"):
            resp = _request("GET", url, headers=_auth_headers(creds2), timeout=60)
    return resp


def _train_post_multipart(
    creds: Dict[str, Any],
    path: str,
    fields: List[Tuple[str, Any]],
    files: Optional[List[Tuple[str, str, bytes, str]]] = None,
    *,
    query: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    train_api = creds.get("train_api") or DEFAULT_TRAIN_API
    body, ctype = _multipart(fields, files)
    url = _join(train_api, path)
    if query:
        url += "?" + urlencode(query)
    headers = _auth_headers(creds)
    headers["Content-Type"] = ctype
    resp = _request("POST", url, headers=headers, data=body, timeout=180)
    if resp.get("code") not in (0, "0"):
        creds2 = _maybe_refresh(creds)
        if creds2.get("token") != creds.get("token"):
            headers["Authorization"] = str(creds2["token"])
            resp = _request("POST", url, headers=headers, data=body, timeout=180)
    return resp


def cmd_records(args: argparse.Namespace) -> None:
    creds = _load_creds()
    fw = args.framework or "1,3,5,11"
    devices = args.device or "36,41,37,32,40,53"
    resp = _train_get(
        creds,
        "v1/api/get_training_records",
        {
            "user_id": creds["user_id"],
            "framework_type": fw,
            "device_type": devices,
            "page": args.page,
            "size": args.size,
        },
    )
    if resp.get("code") not in (0, "0"):
        _die(f"get_training_records failed: {resp.get('code')} {resp.get('msg')}")
    _print({"ok": True, "data": resp.get("data")})


def cmd_status(args: argparse.Namespace) -> None:
    creds = _load_creds()
    params: Dict[str, Any] = {"user_id": creds["user_id"]}
    if args.model_id:
        params["model_id"] = args.model_id
    if args.framework is not None:
        params["framework_type"] = _resolve_framework(args.framework)
    resp = _train_get(creds, "v1/api/train_status", params)
    if resp.get("code") not in (0, "0"):
        _die(f"train_status failed: {resp.get('code')} {resp.get('msg')}")
    _print({"ok": True, "data": resp.get("data")})


def _terminal_status(data: Dict[str, Any]) -> Optional[str]:
    """Return done/error/failed if terminal; else None. Progress may be int/str percent."""
    for key in ("raw_status", "status"):
        val = data.get(key)
        if val is None:
            continue
        s = str(val).strip().lower()
        if s in ("done", "error", "failed", "success"):
            return "done" if s == "success" else s
    return None


def _wait_status(
    creds: Dict[str, Any],
    *,
    model_id: Optional[str],
    framework: Optional[int],
    timeout_s: int,
    interval_s: float,
) -> Dict[str, Any]:
    deadline = time.time() + timeout_s
    last: Dict[str, Any] = {}
    while time.time() < deadline:
        params: Dict[str, Any] = {"user_id": creds["user_id"]}
        if model_id:
            params["model_id"] = model_id
        if framework is not None:
            params["framework_type"] = framework
        resp = _train_get(creds, "v1/api/train_status", params)
        data = resp.get("data") or {}
        last = {"code": resp.get("code"), "data": data}
        terminal = _terminal_status(data)
        if terminal is not None:
            return last
        time.sleep(interval_s)
    last["timeout"] = True
    return last


def cmd_wait(args: argparse.Namespace) -> None:
    creds = _load_creds()
    fw = _resolve_framework(args.framework) if args.framework else None
    result = _wait_status(
        creds,
        model_id=args.model_id,
        framework=fw,
        timeout_s=args.timeout,
        interval_s=args.interval,
    )
    data = result.get("data") or {}
    terminal = _terminal_status(data)
    ok = terminal == "done" and not result.get("timeout")
    _print({"ok": ok, "terminal": terminal, **result})
    if not ok:
        raise SystemExit(1)


def cmd_detect_quick(args: argparse.Namespace) -> None:
    creds = _load_creds()
    device = _resolve_device(args.device)
    framework = FRAMEWORK["detection-quick"]
    fields = [
        ("prompt", args.prompt),
        ("user_id", creds["user_id"]),
        ("framework_type", framework),
        ("device_type", device),
    ]
    resp = _train_post_multipart(creds, "v1/api/create_task", fields)
    if resp.get("code") not in (0, "0"):
        _die(f"create_task failed: {resp.get('code')} {resp.get('msg')}")
    data = resp.get("data") or {}
    model_id = data.get("model_id")
    out: Dict[str, Any] = {
        "ok": True,
        "model_id": model_id,
        "framework_type": framework,
        "device_type": device,
        "prompt": args.prompt,
        "create": data,
    }
    if args.wait:
        waited = _wait_status(
            creds,
            model_id=model_id,
            framework=framework,
            timeout_s=args.timeout,
            interval_s=args.interval,
        )
        out["status"] = waited
        terminal = _terminal_status(waited.get("data") or {})
        out["terminal"] = terminal
        out["ok"] = terminal == "done" and not waited.get("timeout")
        _print(out)
        if not out["ok"]:
            raise SystemExit(1)
        return
    _print(out)


def _image_size(path: Path) -> Tuple[int, int]:
    """Return (width, height) for JPEG/PNG without third-party deps."""
    import struct

    raw = path.read_bytes()
    if len(raw) >= 24 and raw[:8] == b"\x89PNG\r\n\x1a\n":
        return struct.unpack(">II", raw[16:24])
    if len(raw) >= 2 and raw[:2] == b"\xff\xd8":
        i = 2
        while i + 9 < len(raw):
            if raw[i] != 0xFF:
                break
            marker = raw[i + 1]
            if marker in (0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF):
                height, width = struct.unpack(">HH", raw[i + 5 : i + 9])
                return int(width), int(height)
            if marker == 0xD9 or marker == 0xDA:
                break
            length = struct.unpack(">H", raw[i + 2 : i + 4])[0]
            i += 2 + length
    _die(f"cannot read image size (need jpeg/png): {path}")


def build_detection_json(
    image_dir: Path,
    *,
    class_name: str,
    user_id: str,
    max_images: Optional[int],
) -> Dict[str, Any]:
    """Console image-collect detection payload (framework 5).

    pictures[].img is raw base64 (no data: prefix). Default rect = full frame.
    """
    if not image_dir.is_dir():
        _die(f"image dir not found: {image_dir}")
    files = sorted(
        [
            p
            for p in image_dir.iterdir()
            if p.is_file() and p.suffix.lower() in IMAGE_EXTS and not p.name.startswith(".")
        ],
        key=lambda p: p.name,
    )
    if max_images is not None:
        files = files[:max_images]
    if len(files) < 10:
        _die(f"need >=10 labeled images for detection-images; found {len(files)}")
    pictures: List[Dict[str, Any]] = []
    for path in files:
        w, h = _image_size(path)
        pictures.append(
            {
                "id": f"img{uuid.uuid4().hex}",
                "img": _read_image_b64(path, strip_prefix=True),
                "rects": [{"x": 0, "y": 0, "width": w, "height": h}],
            }
        )
    return {"class": class_name, "user_id": user_id, "pictures": pictures}


def cmd_detect_images(args: argparse.Namespace) -> None:
    """Object detection train with labeled images (framework_type=5)."""
    creds = _load_creds()
    device = _resolve_device(args.device)
    framework = FRAMEWORK["detection-images"]
    prompt = args.prompt.strip()
    if not prompt or prompt.isdigit():
        _die("prompt/class name must be non-empty and not pure digits")

    if args.data_json:
        payload = json.loads(Path(args.data_json).read_text(encoding="utf-8"))
        pictures = payload.get("pictures") or []
        labeled = [p for p in pictures if p.get("rects")]
        if len(labeled) < 10:
            _die(f"need >=10 labeled pictures in data_json; found {len(labeled)}")
        payload.setdefault("class", prompt)
        payload.setdefault("user_id", creds["user_id"])
        payload["user_id"] = creds["user_id"]
        if args.prompt:
            payload["class"] = prompt
    else:
        if not args.dir:
            _die("provide --dir (image folder) or --data-json")
        payload = build_detection_json(
            Path(args.dir),
            class_name=prompt,
            user_id=creds["user_id"],
            max_images=args.max_images,
        )

    raw = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    filename = f"{payload.get('class') or prompt}.json"
    fields = [
        ("prompt", payload.get("class") or prompt),
        ("user_id", creds["user_id"]),
        ("framework_type", framework),
        ("device_type", device),
    ]
    files = [("file", filename, raw, "application/json")]
    resp = _train_post_multipart(creds, "v1/api/create_task", fields, files)
    if resp.get("code") not in (0, "0"):
        _die(f"create_task failed: {resp.get('code')} {resp.get('msg')}")
    data = resp.get("data") or {}
    model_id = data.get("model_id")
    out: Dict[str, Any] = {
        "ok": True,
        "model_id": model_id,
        "framework_type": framework,
        "device_type": device,
        "prompt": payload.get("class") or prompt,
        "pictures": len(payload.get("pictures") or []),
        "create": data,
    }
    if args.wait:
        waited = _wait_status(
            creds,
            model_id=model_id,
            framework=framework,
            timeout_s=args.timeout,
            interval_s=args.interval,
        )
        out["status"] = waited
        terminal = _terminal_status(waited.get("data") or {})
        out["terminal"] = terminal
        out["ok"] = terminal == "done" and not waited.get("timeout")
        _print(out)
        if not out["ok"]:
            raise SystemExit(1)
        return
    _print(out)


def _read_image_b64(path: Path, strip_prefix: bool) -> str:
    raw = path.read_bytes()
    import base64

    b64 = base64.b64encode(raw).decode("ascii")
    if strip_prefix:
        return b64
    mime = mimetypes.guess_type(path.name)[0] or "image/jpeg"
    return f"data:{mime};base64,{b64}"


def build_dataset_json(
    dataset_dir: Path,
    *,
    user_id: str,
    epochs: int,
    batch_size: int,
    learning_rate: float,
    strip_prefix: bool,
    max_per_class: Optional[int],
) -> Dict[str, Any]:
    if not dataset_dir.is_dir():
        _die(f"dataset dir not found: {dataset_dir}")
    classes: List[str] = []
    images: Dict[str, List[str]] = {}
    # class = subdirectory name; preserve filesystem order then sort for stability
    # Console requires order of classes array == training label index order.
    subdirs = sorted(
        [p for p in dataset_dir.iterdir() if p.is_dir() and not p.name.startswith(".")],
        key=lambda p: p.name,
    )
    if len(subdirs) < 2:
        _die("need at least 2 class subdirectories")
    for sub in subdirs:
        files = sorted(
            [
                p
                for p in sub.iterdir()
                if p.is_file() and p.suffix.lower() in IMAGE_EXTS
            ],
            key=lambda p: p.name,
        )
        if max_per_class is not None:
            files = files[:max_per_class]
        if not files:
            _die(f"class {sub.name!r} has no images")
        classes.append(sub.name)
        images[sub.name] = [
            _read_image_b64(p, strip_prefix=strip_prefix) for p in files
        ]
    return {
        "userId": user_id,
        "images": images,
        "classes": classes,
        "mainfest": {
            "type": "image",
            "appdata": {
                "publishResults": {},
                "trainEpochs": epochs,
                "trainBatchSize": batch_size,
                "trainLearningRate": learning_rate,
            },
        },
    }


def cmd_dataset_pack(args: argparse.Namespace) -> None:
    creds = _load_creds() if args.user_id is None else None
    user_id = args.user_id or (creds or {}).get("user_id")
    if not user_id:
        _die("user_id required")
    data = build_dataset_json(
        Path(args.dir),
        user_id=str(user_id),
        epochs=args.epochs,
        batch_size=args.batch_size,
        learning_rate=args.learning_rate,
        strip_prefix=args.strip_prefix,
        max_per_class=args.max_per_class,
    )
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(data), encoding="utf-8")
    summary = {
        "ok": True,
        "out": str(out),
        "classes": data["classes"],
        "counts": {c: len(data["images"][c]) for c in data["classes"]},
        "bytes": out.stat().st_size,
    }
    _print(summary)


def cmd_classify_recamera(args: argparse.Namespace) -> None:
    """Backend classification for reCamera (framework_type=11, device_type=40)."""
    creds = _load_creds()
    device = _resolve_device(args.device)
    if device != 40:
        _die("classify-recamera only supports device_type=40 (recamera)")
    framework = FRAMEWORK["classification-recamera"]
    if args.data_json:
        payload = json.loads(Path(args.data_json).read_text(encoding="utf-8"))
    else:
        payload = build_dataset_json(
            Path(args.dir),
            user_id=str(creds["user_id"]),
            epochs=args.epochs,
            batch_size=args.batch_size,
            learning_rate=args.learning_rate,
            strip_prefix=False,
            max_per_class=args.max_per_class,
        )
    for cls, imgs in (payload.get("images") or {}).items():
        if len(imgs) < 20:
            _die(f"reCamera requires >=20 images per class; {cls!r} has {len(imgs)}")
    raw = json.dumps(payload).encode("utf-8")
    file_id = f"{creds['user_id']}-{uuid.uuid4()}"
    filename = f"sensecraft-tf-{file_id}.json"
    fields = [
        ("user_id", creds["user_id"]),
        ("framework_type", framework),
        ("device_type", device),
        ("epochs", args.epochs),
        ("batch_size", args.batch_size),
        ("lr", args.learning_rate),
    ]
    files = [("data_json", filename, raw, "application/json")]
    resp = _train_post_multipart(creds, "v2/api/create_task", fields, files)
    if resp.get("code") not in (0, "0"):
        _die(f"create_task v2 failed: {resp.get('code')} {resp.get('msg')}")
    data = resp.get("data") or {}
    model_id = data.get("model_id")
    out: Dict[str, Any] = {
        "ok": True,
        "model_id": model_id,
        "framework_type": framework,
        "device_type": device,
        "classes": payload.get("classes"),
        "create": data,
    }
    if args.wait:
        waited = _wait_status(
            creds,
            model_id=model_id,
            framework=framework,
            timeout_s=args.timeout,
            interval_s=args.interval,
        )
        out["status"] = waited
        terminal = _terminal_status(waited.get("data") or {})
        out["terminal"] = terminal
        out["ok"] = terminal == "done" and not waited.get("timeout")
        _print(out)
        if not out["ok"]:
            raise SystemExit(1)
        return
    _print(out)


def cmd_download(args: argparse.Namespace) -> None:
    creds = _load_creds()
    # Prefer v2 JSON with download_url when available; fall back to v1 binary.
    params = {"user_id": creds["user_id"], "model_id": args.model_id}
    train_api = creds.get("train_api") or DEFAULT_TRAIN_API
    v2 = _train_get(creds, "v2/api/get_model", params)
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    if v2.get("code") in (0, "0") and isinstance(v2.get("data"), dict):
        data = v2["data"]
        url = data.get("download_url") or data.get("url") or data.get("file_url")
        if url:
            req = Request(url, headers={"Accept": "*/*"})
            with urlopen(req, timeout=120) as resp:
                out.write_bytes(resp.read())
            _print({"ok": True, "out": str(out), "via": "v2", "bytes": out.stat().st_size})
            return
    # v1 binary
    url = _join(train_api, "v1/api/get_model") + "?" + urlencode(
        {
            **params,
            "appid": creds.get("appid") or DEFAULT_APPID,
        }
    )
    req = Request(url, headers={**_auth_headers(creds), "Accept": "*/*"})
    try:
        with urlopen(req, timeout=120) as resp:
            content_type = resp.headers.get("Content-Type", "")
            raw = resp.read()
    except HTTPError as e:
        _die(f"get_model failed: HTTP {e.code}")
    # If JSON error envelope
    if content_type.startswith("application/json") or raw[:1] == b"{":
        try:
            parsed = json.loads(raw.decode("utf-8"))
            if parsed.get("code") not in (0, "0", None):
                _die(f"get_model failed: {parsed.get('code')} {parsed.get('msg')}")
            # maybe nested url
            data = parsed.get("data")
            if isinstance(data, dict) and (data.get("download_url") or data.get("url")):
                u = data.get("download_url") or data.get("url")
                with urlopen(Request(u), timeout=120) as r2:
                    out.write_bytes(r2.read())
                _print({"ok": True, "out": str(out), "via": "v1-json-url", "bytes": out.stat().st_size})
                return
        except Exception:
            pass
    out.write_bytes(raw)
    _print({"ok": True, "out": str(out), "via": "v1-binary", "bytes": out.stat().st_size})


def cmd_stop(args: argparse.Namespace) -> None:
    creds = _load_creds()
    fw = _resolve_framework(args.framework)
    params = {"framework_type": fw, "model_uuid": args.model_id}
    resp = _train_get(creds, "v1/api/stop_task", params)
    if resp.get("code") not in (0, "0"):
        _die(f"stop_task failed: {resp.get('code')} {resp.get('msg')}")
    _print({"ok": True, "data": resp.get("data"), "msg": resp.get("msg")})


def cmd_delete(args: argparse.Namespace) -> None:
    creds = _load_creds()
    params = {"user_id": creds["user_id"], "model_id": args.model_id}
    if args.framework:
        params["framework_type"] = _resolve_framework(args.framework)
    resp = _train_get(creds, "v1/api/del_model", params)
    if resp.get("code") not in (0, "0"):
        _die(f"del_model failed: {resp.get('code')} {resp.get('msg')}")
    _print({"ok": True, "data": resp.get("data"), "msg": resp.get("msg")})


def cmd_collect_serve(args: argparse.Namespace) -> None:
    root = Path(__file__).resolve().parent.parent / "assets" / "collect"
    if not (root / "index.html").is_file():
        _die(f"missing collect page at {root / 'index.html'}")

    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=str(root), **kw)

        def log_message(self, fmt: str, *log_args: Any) -> None:
            sys.stderr.write("%s - %s\n" % (self.address_string(), fmt % log_args))

    server = ThreadingHTTPServer((args.host, args.port), Handler)
    _print(
        {
            "ok": True,
            "url": f"http://{args.host}:{args.port}/",
            "hint": "Open in browser, capture classes, Export ZIP, then unpack into class folders for dataset pack",
        }
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="train_cli.py", description="SenseCraft AI training agent CLI")
    sub = p.add_subparsers(dest="cmd", required=True)

    auth = sub.add_parser("auth", help="credential commands")
    auth_sub = auth.add_subparsers(dest="auth_cmd", required=True)
    init = auth_sub.add_parser(
        "init",
        help="Browser Device Flow (same as sensecraft-cli; never ask for password)",
    )
    init.add_argument("--no-wait", action="store_true", help="Start device auth and exit")
    init.add_argument("--device-code", default=None, help="Finish after browser approval")
    init.add_argument("--timeout", type=int, default=900, help="Poll timeout seconds")
    init.add_argument("--interval", type=float, default=3.0, help="Poll interval seconds")
    init.add_argument("--auth-base", default=None)
    init.add_argument("--train-api", default=None)
    init.add_argument("--appid", default=None)
    init.set_defaults(func=cmd_auth_init)
    st = auth_sub.add_parser("status")
    st.set_defaults(func=cmd_auth_status)
    lo = auth_sub.add_parser("logout")
    lo.set_defaults(func=cmd_auth_logout)

    rec = sub.add_parser("records")
    rec.add_argument("--framework", default="1,3,5,11")
    rec.add_argument("--device", default="36,41,37,32,40,53")
    rec.add_argument("--page", type=int, default=1)
    rec.add_argument("--size", type=int, default=10)
    rec.set_defaults(func=cmd_records)

    status = sub.add_parser("status")
    status.add_argument("--model-id", default=None)
    status.add_argument("--framework", default=None)
    status.set_defaults(func=cmd_status)

    wait = sub.add_parser("wait")
    wait.add_argument("--model-id", required=True)
    wait.add_argument("--framework", default=None)
    wait.add_argument("--timeout", type=int, default=600)
    wait.add_argument("--interval", type=float, default=5.0)
    wait.set_defaults(func=cmd_wait)

    dq = sub.add_parser(
        "detect-quick",
        help="YOLO-World quick detection (text prompt only; requires explicit user consent)",
    )
    dq.add_argument("--prompt", required=True)
    dq.add_argument("--device", default="36")
    dq.add_argument("--wait", action="store_true")
    dq.add_argument("--timeout", type=int, default=600)
    dq.add_argument("--interval", type=float, default=5.0)
    dq.set_defaults(func=cmd_detect_quick)

    di = sub.add_parser(
        "detect-images",
        help="Object detection with labeled images (framework 5; >=10 images)",
    )
    di.add_argument("--prompt", required=True, help="object class name (not pure digits)")
    di.add_argument("--dir", default=None, help="flat folder of jpeg/png; full-frame rects")
    di.add_argument("--data-json", default=None, help="prebuilt Console detection JSON")
    di.add_argument("--device", default="36")
    di.add_argument("--max-images", type=int, default=None)
    di.add_argument("--wait", action="store_true")
    di.add_argument("--timeout", type=int, default=1800)
    di.add_argument("--interval", type=float, default=5.0)
    di.set_defaults(func=cmd_detect_images)

    pack = sub.add_parser("dataset-pack", help="Build Console-compatible data_json from class folders")
    pack.add_argument("--dir", required=True)
    pack.add_argument("--out", required=True)
    pack.add_argument("--user-id", default=None)
    pack.add_argument("--epochs", type=int, default=50)
    pack.add_argument("--batch-size", type=int, default=16)
    pack.add_argument("--learning-rate", type=float, default=0.001)
    pack.add_argument("--strip-prefix", action="store_true")
    pack.add_argument("--max-per-class", type=int, default=None)
    pack.set_defaults(func=cmd_dataset_pack)

    cr = sub.add_parser(
        "classify-recamera",
        help="Cloud classification train for reCamera (needs >=20 images/class)",
    )
    cr.add_argument("--dir", default=None, help="dataset root with class subdirs")
    cr.add_argument("--data-json", default=None, help="prebuilt data_json path")
    cr.add_argument("--device", default="40")
    cr.add_argument("--epochs", type=int, default=50)
    cr.add_argument("--batch-size", type=int, default=16)
    cr.add_argument("--learning-rate", type=float, default=0.001)
    cr.add_argument("--max-per-class", type=int, default=None)
    cr.add_argument("--wait", action="store_true")
    cr.add_argument("--timeout", type=int, default=1800)
    cr.add_argument("--interval", type=float, default=5.0)
    cr.set_defaults(func=cmd_classify_recamera)

    dl = sub.add_parser("download")
    dl.add_argument("--model-id", required=True)
    dl.add_argument("--out", required=True)
    dl.set_defaults(func=cmd_download)

    stop = sub.add_parser("stop")
    stop.add_argument("--model-id", required=True)
    stop.add_argument("--framework", required=True)
    stop.set_defaults(func=cmd_stop)

    delete = sub.add_parser("delete")
    delete.add_argument("--model-id", required=True)
    delete.add_argument("--framework", default=None)
    delete.set_defaults(func=cmd_delete)

    serve = sub.add_parser("collect-serve", help="Serve local webcam capture page")
    serve.add_argument("--host", default="127.0.0.1")
    serve.add_argument("--port", type=int, default=8765)
    serve.set_defaults(func=cmd_collect_serve)

    return p


def main(argv: Optional[List[str]] = None) -> None:
    parser = build_parser()
    args = parser.parse_args(argv)
    args.func(args)


if __name__ == "__main__":
    main()

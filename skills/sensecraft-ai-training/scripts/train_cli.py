#!/usr/bin/env python3
"""SenseCraft AI training CLI. Optional image, serial and TFJS runtimes are loaded on demand."""

from __future__ import annotations

import argparse
import base64
import hashlib
import html
import io
import json
import mimetypes
import os
import sys
import tempfile
import time
import uuid
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Event, Lock, Thread
from typing import Any, Dict, List, Optional, Tuple
from urllib.error import HTTPError, URLError
from urllib.parse import quote, unquote, urlencode, urlsplit
from urllib.request import Request, urlopen

import browser_training
import training_data as dataset

DEFAULT_AUTH_BASE = "https://sensecraft-auth.seeed.cc/authapi/"
DEFAULT_TRAIN_API = "https://sensecraft-train-api.seeed.cc/"
DEFAULT_APPID = "131"
DEFAULT_AI_API = "https://sensecraft.seeed.cc/aiserverapi/"
# Console 6a414c4: constants/sensecraftModel.js and views/model/add.vue limits.
MODEL_NAME_MAX = 64
DESCRIPTION_MAX = 300
# Console latestModel.vue getAdaptedsByDeviceType (training device -> model library devices).
BROWSER_CLASSIFY_DEVICES = (32, 36, 37, 41)
ADAPTEDS = {32: ["7"], 52: ["16"], 40: ["13"], 36: ["11", "12", "14"],
            37: ["11", "12", "14"], 41: ["11", "12", "14"]}
DEVICE_NAMES = {32: "XIAO ESP32S3 Sense", 36: "Grove Vision AI V2", 37: "SenseCAP Watcher",
                40: "reCamera", 41: "SenseCAP A1102", 52: "ReSpeaker"}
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

AUTH_ERRORS = {"11101", "11102", "401"}
HTML_LANG = {"en": "en", "zh": "zh-CN"}
CUES = (
    "Turn it slowly to the left",
    "Turn it slowly to the right",
    "Tilt it up",
    "Tilt it down",
    "Move a little closer",
    "Move a little farther, but keep it easy to see",
    "Slide it to the other side",
    "Change the background",
)


def _die(msg: str, code: int = 1) -> None:
    print(json.dumps({"ok": False, "error": msg}, ensure_ascii=False), file=sys.stderr)
    raise SystemExit(code)


def _print(obj: Any) -> None:
    print(json.dumps(obj, ensure_ascii=False, indent=2))


def _service_ok(resp: Dict[str, Any]) -> bool:
    """upload_model returns a success message with no code; convert uses code 0."""
    if not isinstance(resp, dict) or resp.get("error"):
        return False
    code = resp.get("code")
    if code in (0, "0"):
        return True
    text = str(resp.get("message") or resp.get("msg") or "").lower()
    return code is None and ("success" in text or "uploaded" in text)


def _model_id(data: Any) -> Optional[str]:
    if isinstance(data, dict):
        for key in ("model_id", "modelId", "model_uuid"):
            value = data.get(key)
            if value:
                return str(value)
    return None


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
    data.setdefault("ai_api", DEFAULT_AI_API)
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
            try:
                result = json.loads(raw)
            except json.JSONDecodeError:
                _die("Invalid JSON response from service.")
            if not isinstance(result, dict):
                _die("Invalid service response.")
            return result
    except HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(body)
        except json.JSONDecodeError:
            parsed = {"code": e.code, "msg": body[:500], "data": None}
        if not isinstance(parsed, dict) or parsed.get("code") in (None, 0, "0"):
            parsed = {"code": e.code, "msg": "HTTP request failed", "data": None}
        return parsed
    except URLError as e:
        _die(f"network error: {e}")


def _auth_headers(creds: Dict[str, Any]) -> Dict[str, str]:
    return {"Authorization": str(creds["token"])}


def _refresh(creds: Dict[str, Any]) -> bool:
    """Only replay a rejected request after a successful credential change."""
    refresh = creds.get("refresh_token")
    if not refresh:
        return False
    auth_base = creds.get("auth_base") or DEFAULT_AUTH_BASE
    appid = creds.get("appid") or DEFAULT_APPID
    url = _join(auth_base, "api/v1/auth/refreshToken") + "?" + urlencode(
        {"refreshToken": refresh, "appid": appid}
    )
    body = _request("GET", url, timeout=30)
    code = body.get("code")
    if code not in (0, "0"):
        return False
    data = body.get("data") or {}
    token = data.get("token")
    if not token or token == creds["token"]:
        return False
    if data.get("user_id") is not None and str(data["user_id"]) != str(creds["user_id"]):
        _die("Account changed. Repeat Device Flow.")
    creds["token"] = token
    if data.get("refresh_token"):
        creds["refresh_token"] = data["refresh_token"]
    _save_creds(creds)
    return True


def _authorized_request(creds, method, url, *, timeout, data=None, content_type=None):
    headers = _auth_headers(creds)
    if content_type:
        headers["Content-Type"] = content_type
    result = _request(method, url, headers=headers, timeout=timeout, data=data)
    if str(result.get("code")) in AUTH_ERRORS and _refresh(creds):
        headers.update(_auth_headers(creds))
        result = _request(method, url, headers=headers, timeout=timeout, data=data)
    return result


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
                "expires_in": resp.get("expires_in"),
                "hint": (
                    "Show verification_url to the user unchanged and end this turn. "
                    "After approval, run: python3 scripts/train_cli.py auth init --resume"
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
    if args.resume:
        device_code = pending.get("device_code")
        if not device_code:
            _die("No pending authorization. Run auth init --no-wait.")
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
    auth_base = creds.get("auth_base") or DEFAULT_AUTH_BASE
    url = _join(auth_base, "api/v1/user/getUserOrgInfo")
    resp = _authorized_request(creds, "GET", url, timeout=30)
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
    return _authorized_request(creds, "GET", url, timeout=60)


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
    return _authorized_request(creds, "POST", url, data=body, content_type=ctype, timeout=180)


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
        if s in ("done", "error", "failed", "success", "stopped", "canceled", "cancelled"):
            return "done" if s == "success" else s
    return None


def _wait_status(
    creds: Dict[str, Any],
    *,
    model_id: Optional[str],
    framework: Optional[int],
    timeout_s: int,
    interval_s: float,
    query_by_model: bool = True,
) -> Dict[str, Any]:
    if not model_id or timeout_s <= 0 or interval_s <= 0:
        _die("Polling requires a model ID and a positive timeout and interval.")
    expected = str(model_id)
    deadline = time.monotonic() + timeout_s
    last: Dict[str, Any] = {}
    while time.monotonic() < deadline:
        params: Dict[str, Any] = {"user_id": creds["user_id"]}
        if query_by_model:
            params["model_id"] = expected
        if framework is not None:
            params["framework_type"] = framework
        resp = _train_get(creds, "v1/api/train_status", params)
        if resp.get("code") not in (0, "0"):
            # Browser convert may only be visible on the framework-wide query.
            if query_by_model and framework == FRAMEWORK["classification-browser"]:
                query_by_model = False
                continue
            _die(f"train_status failed for {expected}: {resp.get('code')} {resp.get('msg')}")
        data = resp.get("data") or {}
        if not isinstance(data, dict) or not any(data.get(k) is not None for k in ("raw_status", "status")):
            _die(f"Missing training status for {expected}")
        returned_id = _model_id(data)
        # A framework-only response is the newest job, which may belong to another run.
        if returned_id and str(returned_id) != expected:
            time.sleep(min(interval_s, max(0, deadline - time.monotonic())))
            continue
        if not returned_id and not query_by_model:
            time.sleep(min(interval_s, max(0, deadline - time.monotonic())))
            continue
        data = {**data, "model_id": expected, "modelId": expected}
        last = {"code": resp.get("code"), "data": data}
        if _terminal_status(data) is not None:
            return last
        time.sleep(min(interval_s, max(0, deadline - time.monotonic())))
    if not last:
        last = {
            "code": None,
            "data": {"model_id": expected, "modelId": expected, "status": None},
            "msg": "Timed out before this model appeared in train_status.",
        }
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


def _finish_job(args, creds, resp, device, framework, **details):
    if not _service_ok(resp):
        _die(f"Task submission failed: {resp.get('code')} {resp.get('msg') or resp.get('message')}")
    data = resp.get("data")
    model_id = _model_id(data)
    if not model_id:
        _die("No model ID returned. Check records before creating another job.")
    out: Dict[str, Any] = {
        "ok": True,
        "model_id": model_id,
        "framework_type": framework,
        "device_type": device,
        **details,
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
        status_data = waited.get("data") or {}
        out["model_id"] = _model_id(status_data) or model_id
        terminal = _terminal_status(status_data)
        out["terminal"] = terminal
        out["ok"] = terminal == "done" and not waited.get("timeout")
        _print(out)
        if not out["ok"]:
            raise SystemExit(1)
        return
    _print(out)


def cmd_detect(args: argparse.Namespace) -> None:
    device = _resolve_device(args.device)
    # Console 6a414c4, detection.vue: both detection selectors have these three targets.
    if device not in (36, 37, 41):
        _die("Select a supported detection target: Grove Vision AI V2, Watcher or A1102.")
    prompt = args.prompt.strip()
    if not dataset.valid_name(prompt) or prompt.isdigit():
        _die("prompt/class name must be non-empty and not pure digits")

    files = []
    count = 0
    framework = FRAMEWORK["detection-quick"]
    if args.cmd == "detect-images":
        framework = FRAMEWORK["detection-images"]
        if args.data_json:
            payload = json.loads(Path(args.data_json).read_text(encoding="utf-8"))
        else:
            payload = dataset.detection_payload(Path(args.dir), prompt, args.max_images)
        dataset.validate_detection(payload, prompt)
        count = len(payload["pictures"])
        if args.check_only:
            _print({"ok": True, "pictures": count, "class": prompt, "device_type": device})
            return
    creds = _load_creds()
    if count:
        raw = json.dumps({"class": prompt, "user_id": creds["user_id"], "pictures": payload["pictures"]}).encode()
        files.append(("file", f"{prompt}.json", raw, "application/json"))
    fields = [
        ("prompt", prompt),
        ("user_id", creds["user_id"]),
        ("framework_type", framework),
        ("device_type", device),
    ]
    resp = _train_post_multipart(creds, "v1/api/create_task", fields, files)
    _finish_job(args, creds, resp, device, framework, prompt=prompt, pictures=count)


def _read_image_b64(path: Path, strip_prefix: bool, seen: set) -> str:
    raw = path.read_bytes()
    _, _, mime = dataset.inspect_image(raw, seen)
    b64 = base64.b64encode(raw).decode("ascii")
    if strip_prefix:
        return b64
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
    # For a capture session the shot list, not filesystem order, defines label indices.
    plan = dataset.read_plan(dataset_dir)
    if plan and plan["task"] != "classification":
        raise ValueError("Expected a classification collection.")
    names = plan["groups"] if plan else sorted(
        p.name for p in dataset_dir.iterdir() if p.is_dir() and not p.name.startswith(".")
    )
    subdirs = [dataset_dir / name for name in dataset.validate_groups(dataset_dir, names)]
    seen = set()
    if len(subdirs) < 2:
        raise ValueError("Need at least two groups for classification.")
    for sub in subdirs:
        files = dataset.photos(sub)
        if max_per_class is not None:
            files = files[:max_per_class]
        if not files:
            raise ValueError(f"Class {sub.name!r} has no images.")
        classes.append(sub.name)
        images[sub.name] = [
            _read_image_b64(p, strip_prefix=strip_prefix, seen=seen) for p in files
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


def _classification_input(args, user_id, minimum):
    if args.epochs < 1 or args.batch_size < 1 or not 0 < args.learning_rate < float("inf"):
        _die("Invalid training parameters.")
    if args.data_json:
        payload = json.loads(Path(args.data_json).read_text(encoding="utf-8"))
        dataset.validate_classes(payload, minimum)
        payload["userId"] = user_id
    else:
        payload = build_dataset_json(
            Path(args.dir),
            user_id=user_id,
            epochs=args.epochs,
            batch_size=args.batch_size,
            learning_rate=args.learning_rate,
            strip_prefix=False,
            max_per_class=args.max_per_class,
        )
        for label, images in payload["images"].items():
            if label.isdigit() or len(images) < minimum:
                _die(f"{label}: use a nonnumeric label and at least {minimum} unique images.")
    return payload


def cmd_classify_recamera(args: argparse.Namespace) -> None:
    device = _resolve_device(args.device)
    if device != 40:
        _die("classify-recamera only supports device_type=40 (recamera)")
    framework = FRAMEWORK["classification-recamera"]
    payload = _classification_input(args, "", 20)
    if args.check_only:
        _print({"ok": True, "classes": payload["classes"], "counts": {
            label: len(images) for label, images in payload["images"].items()}})
        return
    creds = _load_creds()
    payload["userId"] = creds["user_id"]
    raw = json.dumps(payload).encode("utf-8")
    # Console uuid(32) has no hyphens; backend splits filename on '-'.
    file_id = f"{creds['user_id']}-{uuid.uuid4().hex}"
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
    _finish_job(args, creds, resp, device, framework, classes=payload["classes"])


def watcher_input(root):
    plan = dataset.read_plan(root)
    if not plan or plan.get("device") not in BROWSER_CLASSIFY_DEVICES:
        raise ValueError("Expected a browser classification collection (Watcher, Grove Vision AI V2, A1102 or XIAO ESP32S3 Sense).")
    return build_dataset_json(root, user_id="", epochs=50, batch_size=16,
                              learning_rate=0.001, strip_prefix=False, max_per_class=None)


def _resize_data_url(data_url: str, size: int) -> str:
    """Center-crop and resize a data-URL image to size x size RGB JPEG for INT8 calibration."""
    from PIL import Image

    raw = base64.b64decode(data_url.split(",", 1)[1])
    with Image.open(io.BytesIO(raw)) as im:
        im = im.convert("RGB")
        w, h = im.size
        side = min(w, h)
        left, top = (w - side) // 2, (h - side) // 2
        im = im.crop((left, top, left + side, top + side)).resize((size, size), Image.Resampling.BILINEAR)
        buf = io.BytesIO()
        im.save(buf, format="JPEG", quality=92)
    return "data:image/jpeg;base64," + base64.b64encode(buf.getvalue()).decode("ascii")


def cmd_convert_watcher(args: argparse.Namespace) -> None:
    root = Path(args.dir)
    payload = watcher_input(root)
    path = root / browser_training.MODEL_FILE
    if not path.is_file():
        _die("Train the Watcher classifier in the local collection page first.")
    model = json.loads(path.read_text(encoding="utf-8"))
    weights = browser_training.validate(model, payload)
    details = {"classes": payload["classes"], "validation": model["validation"]}
    if args.check_only:
        _print({"ok": True, **details})
        return

    # Console trainModel.vue: fileId = user_id + '-' + uuid(32) without extra hyphens
    # (backend splits filename on '-' to extract user_id and model_id).
    creds = _load_creds()
    suffix = f"{creds['user_id']}-{uuid.uuid4().hex}"
    files = [
        ("model.json", "model.json", json.dumps(model["topology"]).encode(), "application/json"),
        ("model.weights.bin", "model.weights.bin", weights, "application/octet-stream"),
    ]
    uploaded = _train_post_multipart(creds, f"v1/api/upload_model/sensecraft-model-{suffix}", [], files)
    if not _service_ok(uploaded):
        _die(
            "Model upload failed: "
            f"{uploaded.get('code')} {uploaded.get('msg') or uploaded.get('message')}. "
            "Conversion was not submitted."
        )
    # Keep metadata.labels as class indices; classes carry the display names.
    # Resize calibration images to model input size (224x224) matching browser training.
    image_size = int((model.get("metadata") or {}).get("imageSize") or 224)
    convert_payload = {
        **payload,
        "userId": creds["user_id"],
        "metadata": model["metadata"],
        "images": {
            label: [_resize_data_url(img, image_size) for img in imgs]
            for label, imgs in payload["images"].items()
        },
    }
    framework, device = FRAMEWORK["classification-browser"], int(dataset.read_plan(root)["device"])
    fields = [("framework_type", framework), ("device_type", device)]
    resp = _train_post_multipart(
        creds, "v1/api/convert_by_json", fields,
        [("file", f"sensecraft-tf-{suffix}.json", json.dumps(convert_payload).encode(), "application/json")],
        query={"user_id": creds["user_id"], "appid": creds.get("appid") or DEFAULT_APPID, **dict(fields)},
    )
    _finish_job(args, creds, resp, device, framework, upload=uploaded.get("message"), **details)


def cmd_metrics(args: argparse.Namespace) -> None:
    # Console 6a414c4 trainModel.vue getTrainingEpochMetrics, reCamera classification only.
    creds = _load_creds()
    response = _train_get(creds, "v1/api/get_training_epoch_metrics",
                          {"model_id": args.model_id, "user_id": creds["user_id"], "limit": 2000})
    if response.get("code") not in (0, "0"):
        _die(f"Cannot read validation metrics: {response.get('code')}")
    series = (response.get("data") or {}).get("series") or {}
    if not series.get("val_acc"):
        _die("No validation accuracy reported for this model.")
    _print({"ok": True, "model_id": args.model_id, "validation_accuracy": series["val_acc"][-1],
            "validation_loss": (series.get("val_loss") or [None])[-1]})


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


def _ai_get(creds: Dict[str, Any], path: str, params: Dict[str, Any]) -> Dict[str, Any]:
    q = {**params, "appid": creds.get("appid") or DEFAULT_APPID}
    url = _join(creds.get("ai_api") or DEFAULT_AI_API, path) + "?" + urlencode(q)
    return _authorized_request(creds, "GET", url, timeout=60)


def _fetch_bytes(url: str, headers: Optional[Dict[str, str]] = None) -> bytes:
    try:
        with urlopen(Request(url, headers={"Accept": "*/*", **(headers or {})}), timeout=180) as resp:
            raw = resp.read()
    except (HTTPError, URLError):
        _die("Model file download failed. Check the network and retry.")
    if not raw:
        _die("Downloaded model file is empty.")
    return raw


def _fetch_train_model(creds: Dict[str, Any], model_id: str, device: int) -> bytes:
    # Console trainModelDownloadUtils.fetchTrainModelBlob: converted file for this device.
    url = _join(creds.get("train_api") or DEFAULT_TRAIN_API, "v1/api/get_model") + "?" + urlencode({
        "user_id": creds["user_id"], "model_id": model_id, "device_type": device,
        "appid": creds.get("appid") or DEFAULT_APPID,
    })
    raw = _fetch_bytes(url, _auth_headers(creds))
    if raw[:1] == b"{":
        try:
            parsed = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            parsed = None
        if isinstance(parsed, dict):
            _die(f"Converted model is not available: {parsed.get('code')} {parsed.get('msg')}")
    return raw


def _task_for(framework: int) -> int:
    # Console latestModel.vue deployFn: 2 classification, 1 detection, 6 audio.
    if framework == FRAMEWORK["audio"]:
        return 6
    if framework in (FRAMEWORK["detection-quick"], FRAMEWORK["detection-images"]):
        return 1
    return 2


def _save_details(args: argparse.Namespace) -> Dict[str, Any]:
    device = _resolve_device(args.device)
    framework = _resolve_framework(args.framework)
    if device not in ADAPTEDS:
        _die("Saving is supported for Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense and reCamera.")
    labels = [x.strip() for x in args.label or [] if x.strip()]
    if args.dir:
        plan = dataset.read_plan(Path(args.dir))
        if not plan:
            _die("No collection plan in --dir; pass --label in label-index order instead.")
        labels = list(plan["groups"])
    if not labels:
        _die("Labels are required, in the same order as the trained model.")
    counts = {}
    if args.dir:
        root = Path(args.dir)
        for label in labels:
            if (root / label).is_dir():
                counts[label] = len(dataset.photos(root / label))
    name = (args.name or "").strip()
    if not name or len(name) > MODEL_NAME_MAX:
        _die(f"Model name must be 1-{MODEL_NAME_MAX} characters.")
    task = _task_for(framework)
    kind = {1: "Object detection", 2: "Image classification", 6: "Sound classification"}[task]
    description = (args.description or "").strip() or (
        f"{kind} for {DEVICE_NAMES[device]}. Labels: {', '.join(labels)}. "
        f"Trained with SenseCraft AI training (job {args.model_id})."
    )
    if len(description) > DESCRIPTION_MAX:
        _die(f"Description must be at most {DESCRIPTION_MAX} characters.")
    return {
        "name": name,
        "description": description,
        "labels": labels,
        "task": kind,
        "target_device": DEVICE_NAMES[device],
        "device_type": device,
        # Console trainModelSaveUtils: tflite for 32/36/37/41/52, cvimodel for reCamera.
        "format": "cvimodel" if device == 40 else "TFLite",
        "precision": "INT8",
        "version": "1.0.0",
        "visibility": "private (only your account)",
        "training_job_id": args.model_id,
        "_counts": counts,
        "_task": task,
        "_model_format": 5 if device == 40 else 2,
    }


def _model_content(details: Dict[str, Any]) -> str:
    """Rich-text model details (Console `content`) generated from the save details."""
    esc = html.escape
    items = []
    for label in details["labels"]:
        count = (details.get("_counts") or {}).get(label)
        suffix = f" ({count} training photos)" if count else ""
        items.append(f"<li><strong>{esc(label)}</strong>{esc(suffix)}</li>")
    return (
        f"<p>{esc(details['description'])}</p>"
        "<h3>Labels</h3>"
        f"<ul>{''.join(items)}</ul>"
        "<h3>Model details</h3>"
        "<ul>"
        f"<li>Task: {esc(details['task'])}</li>"
        f"<li>Target device: {esc(details['target_device'])}</li>"
        f"<li>Format: {esc(details['format'])} ({esc(details['precision'])})</li>"
        f"<li>Version: {esc(details['version'])}</li>"
        f"<li>Training job: {esc(str(details['training_job_id']))}</li>"
        "</ul>"
        "<h3>How to use</h3>"
        f"<p>Point the {esc(details['target_device'])} camera at the scene. "
        "The model reports the label above with the highest score; deploy it from "
        "the training assistant to run it on the device.</p>"
    )


def _public(details: Dict[str, Any]) -> Dict[str, Any]:
    return {k: v for k, v in details.items() if not k.startswith("_")}


def _upload_cover(creds: Dict[str, Any], model_id: str, cover_path: Optional[Path]) -> str:
    """Upload a model cover image (file_type=1, <=2MB) and return its file_url."""
    if not cover_path or not cover_path.is_file():
        return ""
    from PIL import Image

    with Image.open(cover_path) as im:
        im = im.convert("RGB")
        im.thumbnail((800, 800), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        im.save(buf, format="JPEG", quality=88)
    raw = buf.getvalue()
    slot = _ai_get(creds, "user/acquire_file_url", {"file_name": f"{model_id}_cover.jpg", "file_type": 1})
    data = slot.get("data") or {}
    if slot.get("code") not in (0, "0") or not data.get("upload_url") or not data.get("file_url"):
        return ""
    try:
        with urlopen(Request(data["upload_url"], data=raw, method="PUT",
                             headers={"Content-Type": "application/octet-stream"}), timeout=60):
            pass
    except (HTTPError, URLError):
        return ""
    return str(data["file_url"])


def _pick_cover(args: argparse.Namespace, labels: List[str]) -> Optional[Path]:
    if args.cover:
        p = Path(args.cover)
        if not p.is_file():
            _die(f"Cover image not found: {p}")
        return p
    if args.dir and labels:
        root = Path(args.dir)
        for label in labels:
            photos = dataset.photos(root / label)
            if photos:
                return photos[0]
    return None


def cmd_save(args: argparse.Namespace) -> None:
    details = _save_details(args)
    cover_path = _pick_cover(args, details["labels"])
    if not args.confirm_save:
        _print({"ok": True, "confirm_required": True, "model": _public(details),
                "cover": str(cover_path) if cover_path else None})
        return
    creds = _load_creds()
    device, model_id = details["device_type"], args.model_id
    raw = _fetch_train_model(creds, model_id, device)
    # Console trainModelSaveUtils.downloadAndUploadTrainModelFile: store the file, then create_model.
    file_name = f"{model_id}_vela.tflite"
    slot = _ai_get(creds, "user/acquire_file_url", {"file_name": file_name, "file_type": 2})
    data = slot.get("data") or {}
    if slot.get("code") not in (0, "0") or not data.get("upload_url") or not data.get("file_url"):
        _die(f"Could not get a storage slot: {slot.get('code')} {slot.get('msg')}")
    try:
        with urlopen(Request(data["upload_url"], data=raw, method="PUT",
                             headers={"Content-Type": "application/octet-stream"}), timeout=180):
            pass
    except (HTTPError, URLError):
        _die("Model file upload failed. Nothing was saved.")
    stored = _fetch_bytes(f"{data['file_url']}?timestamp={int(time.time() * 1000)}")
    if len(stored) != len(raw):
        _die("Uploaded model file could not be verified. Nothing was saved.")
    pic_url = _upload_cover(creds, model_id, cover_path)
    body = {
        "name": details["name"],
        "description": details["description"],
        "content": _model_content(details),
        "preparation": [],
        "adapteds": ADAPTEDS[device],
        "pic_url": pic_url,
        "task": details["_task"],
        "labels": [{"object_id": i, "object_name": n} for i, n in enumerate(details["labels"])],
        "file_url": data["file_url"],
        "version": details["version"],
        "checksum": hashlib.md5(raw).hexdigest(),
        "be_public": 0,
        "precision": "1",
        "scenario": "1",
        "model_format": details["_model_format"],
    }
    created = _authorized_request(
        creds, "POST", _join(creds.get("ai_api") or DEFAULT_AI_API, "model/create_model"),
        data=json.dumps(body).encode("utf-8"), content_type="application/json", timeout=60,
    )
    if created.get("code") not in (0, "0") or not created.get("data"):
        _die(f"Save to SenseCraft failed: {created.get('code')} {created.get('msg')}")
    saved_id = str(created["data"])
    view = _ai_get(creds, "model/view_model", {"model_id": saved_id})
    out = {"ok": True, "saved_model_id": saved_id, "model": _public(details),
           "pic_url": pic_url, "bytes": len(raw)}
    if view.get("code") in (0, "0") and isinstance(view.get("data"), dict):
        out["model"]["name"] = view["data"].get("name") or details["name"]
    _print(out)


def cmd_deploy_watcher(args: argparse.Namespace) -> None:
    import watcher_flash

    creds = _load_creds()
    # Console watcher/deploy.vue deployFn -> getModelFile -> getFile: library model by saved id.
    view = _ai_get(creds, "model/view_model", {"model_id": args.saved_id})
    detail = view.get("data") if view.get("code") in (0, "0") else None
    if not isinstance(detail, dict):
        _die(f"Saved model not found: {view.get('code')} {view.get('msg')}")
    adapted = {str(x.get("id") if isinstance(x, dict) else x) for x in detail.get("adapteds") or []}
    if adapted and not adapted & set(ADAPTEDS[DEVICE_TYPES["watcher"]]):
        _die("This saved model is not for SenseCAP Watcher.")
    classes = [x.get("object_name") for x in detail.get("labels") or []]
    summary = {"saved_model_id": args.saved_id, "name": detail.get("name"),
               "labels": classes, "target_device": DEVICE_NAMES[37], "port": args.port}
    if not args.confirm_flash:
        _print({"ok": True, "confirm_required": True, "deploy": summary})
        return
    applied = _ai_get(creds, "model/apply_model", {"model_id": args.saved_id})
    try:
        snapshot = json.loads((applied.get("data") or {}).get("model_snapshot") or "")
        url = snapshot["arguments"]["url"]
    except (TypeError, ValueError, KeyError):
        _die(f"Saved model file is not available: {applied.get('code')} {applied.get('msg')}")
    raw = _fetch_bytes(url)
    info = {
        "model_id": snapshot.get("model_id"),
        "version": snapshot.get("version"),
        "arguments": snapshot.get("arguments"),
        "model_name": detail.get("name"),
        "model_format": snapshot.get("model_format"),
        "task": detail.get("task"),
        "author": detail.get("author_name"),
        "classes": classes,
        "checksum": snapshot.get("checksum") or hashlib.md5(raw).hexdigest(),
    }
    last = [-1]

    def progress(block: int, total: int) -> None:
        step = block * 10 // max(1, total)
        if step != last[0]:
            last[0] = step
            print(f"flashing {step * 10}%", file=sys.stderr, flush=True)

    try:
        result = watcher_flash.deploy_model(args.port, raw, info, progress)
    except (ValueError, OSError) as e:
        _die(str(e))
    _print({"ok": True, "deploy": summary, "bytes": len(raw), "device": result})


def cmd_collect_select(args: argparse.Namespace) -> None:
    dataset.select_group(Path(args.dataset_dir).resolve(), args.group)
    _print({"ok": True, "group": args.group})


def cmd_collect_record(args: argparse.Namespace) -> None:
    root = Path(args.dataset_dir).resolve()
    plan = dataset.read_plan(root)
    if not plan or args.group not in plan["groups"]:
        _die("Start a collection with this group before recording.")
    dataset.select_group(root, args.group)
    dataset.write_json(root / dataset.RECORD, {"on": args.on, "group": args.group})
    _print({"ok": True, "recording": args.on, "group": args.group})


def cmd_capture_watcher(args: argparse.Namespace) -> None:
    from watcher_capture import capture_watcher

    root = Path(args.dataset_dir).resolve()
    plan = dataset.read_plan(root)
    if not plan or plan.get("source") != "device" or args.group not in plan["groups"]:
        _die("Start a device collection with this group before sampling.")
    dataset.select_group(root, args.group)
    plan = {**plan, "port": args.port}
    dataset.write_json(root / dataset.PLAN, plan)
    saved = skipped = 0
    for jpeg in capture_watcher(args.port, args.count, args.interval):
        try:
            dataset.save_photo(root, plan["groups"], args.group, jpeg)
            saved += 1
        except dataset.DuplicateImage:
            skipped += 1
    _print({"ok": bool(saved), "group": args.group, "saved": saved, "duplicates": skipped, "port": args.port})
    if not saved:
        raise SystemExit(1)


def cmd_collect_serve(args: argparse.Namespace) -> None:
    assets = Path(__file__).resolve().parent.parent / "assets" / "collect"
    # Only expose the agreed class folders, never the workspace or credentials.
    root = Path(args.dataset_dir or tempfile.mkdtemp(prefix="sensecraft-")).resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    previous = dataset.read_plan(root) or {}
    task = args.task or previous.get("task", "classification")
    source = args.source or previous.get("source", "computer")
    device = _resolve_device(args.device) if args.device else previous.get("device")
    goal = args.goal if args.goal is not None else previous.get("goal", 10 if task == "detection" else 20)
    if type(goal) is not int or goal < 1:
        _die("goal must be positive")
    groups = dataset.validate_groups(root, args.group or previous.get("groups", ["Photos"]))
    if task == "detection" and len(groups) != 1:
        _die("Use one object group for detection.")
    lang = args.lang or previous.get("lang")
    if lang not in HTML_LANG:
        lang = "en"
    plan = {"task": task, "source": source, "groups": groups, "goal": goal, "device": device, "lang": lang}
    if args.himax_port or previous.get("port"):
        plan["port"] = args.himax_port or previous.get("port")
    watcher = task == "classification" and device in BROWSER_CLASSIFY_DEVICES
    live = {"jpeg": b"", "seq": 0, "recording": False, "saved": 0, "skipped": 0, "cue": "", "error": ""}
    stop_live = Event()
    captured: Dict[str, Path] = {}
    lock = Lock()

    def trained_model():
        path = root / browser_training.MODEL_FILE
        if not path.is_file():
            return None
        return json.loads(path.read_text(encoding="utf-8"))

    def add_group(name: str) -> None:
        if task == "detection":
            raise ValueError("Detection supports a single group.")
        dataset.validate_groups(root, groups + [name])
        (root / name).mkdir(mode=0o700, exist_ok=True)
        dataset.write_json(root / dataset.PLAN, {**plan, "groups": groups + [name]})
        groups.append(name)
        dataset.select_group(root, name)

    def photo_url(path: Path) -> str:
        return "/photo/" + quote(f"{path.parent.name}/{path.name}") + f"?v={path.stat().st_mtime_ns}"

    def locate(url: str) -> Path:
        parts = unquote(urlsplit(url).path).split("/")
        if len(parts) == 4 and parts[1] == "photo" and parts[2] in groups:
            path = root / parts[2] / parts[3]
            if dataset.is_photo(path) and photo_url(path) == url:
                return path
        raise ValueError("Photo changed. Refresh the collection.")

    def entry(path: Path) -> dict:
        url = photo_url(path)
        boxes = []
        if task == "detection":
            size, digest, _ = dataset.file_info(path)
            boxes = dataset.read_boxes(path, digest, size)
        return {"url": url, "removable": url in captured, "rects": boxes}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args: Any) -> None:
            pass  # Camera file names do not belong in terminal logs.

        def reply(self, data: bytes, mime: str, status: int = 200, cache: bool = True) -> None:
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            # Image URLs include the file version; do not reload a whole batch after each shot.
            store = cache and mime.startswith("image/")
            self.send_header("Cache-Control", "private, max-age=60" if store else "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Cross-Origin-Resource-Policy", "same-origin")
            self.send_header("Content-Security-Policy", "default-src 'self'; img-src 'self' data:; frame-ancestors 'none'")
            self.end_headers()
            try:
                self.wfile.write(data)
            except ConnectionError:
                pass  # The tab closed or canceled a preview request.

        def do_GET(self) -> None:
            if self.headers.get("Host") != address:
                return self.send_error(403)
            route = unquote(urlsplit(self.path).path)
            if route in ("/", "/index.html", "/collect.css", "/collect.js", "/watcher.js",
                         "/i18n.js", "/preview.html", "/preview.js"):
                asset = assets / (route[1:] or "index.html")
                data = asset.read_bytes()
                if asset.suffix == ".html":
                    # Pages read <html lang> before first paint to pick their text.
                    data = data.replace(b'<html lang="en">', f'<html lang="{HTML_LANG[lang]}">'.encode(), 1)
                return self.reply(data, mimetypes.guess_type(asset.name)[0] or "text/plain")
            try:
                if watcher and route.startswith("/runtime/"):
                    return self.reply(*browser_training.asset(CONFIG_DIR / "browser-v1", route[len("/runtime/"):]))
                if watcher and route == "/watcher-input":
                    with lock:
                        payload = watcher_input(root)
                        payload["snapshot"] = browser_training.snapshot(payload)
                    return self.reply(json.dumps(payload).encode(), "application/json")
                if watcher and route in ("/preview/model.json", "/preview/weights.bin", "/preview/metadata.json"):
                    with lock:
                        model = trained_model()
                        if not model:
                            raise ValueError("Train the classifier before opening preview.")
                        payload = watcher_input(root)
                        weights = browser_training.validate(model, payload)
                    if route.endswith("weights.bin"):
                        return self.reply(weights, "application/octet-stream")
                    if route.endswith("metadata.json"):
                        meta = dict(model["metadata"])
                        meta["labels"] = payload["classes"]
                        return self.reply(json.dumps(meta).encode(), "application/json")
                    topology = dict(model["topology"])
                    topology["weightsManifest"] = [{
                        "paths": ["./weights.bin"],
                        "weights": topology["weightsManifest"][0]["weights"],
                    }]
                    return self.reply(json.dumps(topology).encode(), "application/json")
                if route in ("/device-frame", "/live.jpg"):
                    with lock:
                        jpeg = live["jpeg"]
                    if not jpeg:
                        raise ValueError(live["error"] or "Waiting for the device picture.")
                    return self.reply(jpeg, "image/jpeg", cache=False)
                if route == "/collection":
                    with lock:
                        current = dataset.read_plan(root) or plan
                        if current.get("port"):
                            plan["port"] = current["port"]
                        items = []
                        for group in groups:
                            entries = [entry(path) for path in dataset.photos(root / group)]
                            items.append({"name": group, "photos": entries})
                        selection = json.loads((root / dataset.SELECTION).read_text(encoding="utf-8"))
                        record_path = root / dataset.RECORD
                        record = json.loads(record_path.read_text(encoding="utf-8")) if record_path.is_file() else {}
                        recording = {"on": bool(record.get("on")) and record.get("group") in groups,
                                     "group": record.get("group") if record.get("group") in groups else None}
                        model = trained_model()
                    data = {
                        **plan,
                        "groups": items,
                        "selection": selection,
                        "trained": bool(model),
                        "validation": (model or {}).get("validation"),
                        "live": {key: live[key] for key in ("recording", "saved", "skipped", "cue", "error")},
                        "recording": recording,
                    }
                    return self.reply(json.dumps(data).encode(), "application/json")
                if route == "/sensecraft-dataset.zip":
                    archive = io.BytesIO()
                    with lock, zipfile.ZipFile(archive, "w") as bundle:
                        bundle.writestr(dataset.PLAN, json.dumps(plan))
                        for group in groups:
                            for photo in dataset.photos(root / group):
                                bundle.write(photo, f"{group}/{photo.name}")
                                if task == "detection" and entry(photo)["rects"]:
                                    boxes = dataset.annotation_file(photo)
                                    bundle.write(boxes, f"{group}/{boxes.name}")
                    return self.reply(archive.getvalue(), "application/zip")
                if route.startswith("/photo/"):
                    path = locate(self.path)
                    return self.reply(path.read_bytes(), mimetypes.guess_type(path.name)[0] or "image/jpeg")
            except ValueError as exc:
                return self.reply(json.dumps({"error": str(exc)}).encode(), "application/json", 400)
            except OSError:
                return self.send_error(409)
            self.send_error(404)

        def do_POST(self) -> None:
            if self.headers.get("Host") != address or self.headers.get("Origin") != f"http://{address}":
                return self.send_error(403)
            try:
                length = int(self.headers.get("Content-Length", "0"))
                if not 0 < length <= 16 * 1024 * 1024:
                    return self.send_error(413)
                body = self.rfile.read(length)
                with lock:
                    if watcher and self.path == "/watcher-model":
                        browser_training.save(root, json.loads(body), watcher_input(root))
                    elif self.path == "/record":
                        group = body.decode().strip()
                        recording = not group.startswith("off")
                        if ":" in group:
                            recording, group = group.split(":", 1)
                            recording = recording != "off"
                        elif group in ("on", "off", ""):
                            recording = group != "off"
                            group = json.loads((root / dataset.SELECTION).read_text(encoding="utf-8"))["group"]
                        if group not in groups:
                            raise ValueError("Unknown capture group.")
                        dataset.select_group(root, group)
                        dataset.write_json(root / dataset.RECORD, {"on": recording, "group": group})
                        live["recording"] = recording
                        live["saved"] = live["skipped"] = 0
                    elif self.path == "/group":
                        add_group(body.decode())
                    elif self.path == "/annotations" and task == "detection":
                        annotation = json.loads(body)
                        if not isinstance(annotation, dict) or not isinstance(annotation.get("url"), str):
                            raise ValueError("A photo URL is required.")
                        path = locate(annotation["url"])
                        size, digest, _ = dataset.inspect_image(path.read_bytes())
                        rects = dataset.check_boxes(annotation.get("rects"), size)
                        dataset.write_json(dataset.annotation_file(path), {"digest": digest, "rects": rects})
                    elif self.path == "/remove":
                        # Never delete an original supplied by the user or device.
                        url = body.decode()
                        path = captured.get(url)
                        if not path or not dataset.is_photo(path) or photo_url(path) != url:
                            return self.send_error(403)
                        path.unlink()
                        dataset.annotation_file(path).unlink(missing_ok=True)
                        del captured[url]
                    elif self.path.startswith("/capture/"):
                        group = unquote(self.path[len("/capture/"):])
                        path = dataset.save_photo(root, groups, group, body)
                        captured[photo_url(path)] = path
                    else:
                        return self.send_error(404)
                self.reply(b"{}", "application/json")
            except ValueError as exc:
                status = 409 if isinstance(exc, dataset.DuplicateImage) else 400
                self.reply(json.dumps({"error": str(exc)}).encode(), "application/json", status)
            except OSError:
                self.send_error(400)

    def live_loop() -> None:
        from watcher_capture import WatcherSession

        cue = 0
        changed = time.monotonic()
        while not stop_live.is_set():
            disk = dataset.read_plan(root) or {}
            if disk.get("port"):
                plan["port"] = disk["port"]
            port = plan.get("port")
            if source != "device" or not isinstance(port, str) or not port:
                stop_live.wait(0.5)
                continue
            try:
                with WatcherSession(port) as session:
                    for _ in range(2):
                        session.frame()
                    while not stop_live.is_set() and plan.get("port") == port:
                        jpeg = session.frame()
                        record = {}
                        record_path = root / dataset.RECORD
                        if record_path.is_file():
                            record = json.loads(record_path.read_text(encoding="utf-8"))
                        group = record.get("group")
                        recording = bool(record.get("on")) and group in groups
                        with lock:
                            live["jpeg"] = jpeg
                            live["seq"] += 1
                            live["recording"] = recording
                            live["error"] = ""
                            if recording and time.monotonic() - changed > 3:
                                cue = (cue + 1) % len(CUES)
                                changed = time.monotonic()
                            if recording:
                                try:
                                    dataset.save_photo(root, groups, group, jpeg)
                                    live["saved"] += 1
                                    if len(dataset.photos(root / group)) >= goal:
                                        dataset.write_json(record_path, {"on": False, "group": group})
                                        live["recording"] = False
                                except dataset.DuplicateImage:
                                    live["skipped"] += 1
                            else:
                                changed = time.monotonic()
                            # Keys are translated by the page (assets/collect/i18n.js).
                            live["cue"] = f"cue{cue}" if live["recording"] else "watchThenShoot"
                        time.sleep(0.35)
            except Exception as exc:
                with lock:
                    live["error"] = str(exc)
                    live["recording"] = False
                stop_live.wait(1)

    with ThreadingHTTPServer((args.host, args.port), Handler) as server:
        address = f"{args.host}:{server.server_port}"
        for name in groups:
            (root / name).mkdir(mode=0o700, exist_ok=True)
        dataset.write_json(root / dataset.PLAN, plan)
        dataset.select_group(root, groups[0])
        if source == "device":
            Thread(target=live_loop, daemon=True).start()
        _print({"ok": True, "url": f"http://{address}/", "dataset_dir": str(root), "groups": groups})
        sys.stdout.flush()
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            stop_live.set()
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
    flow = init.add_mutually_exclusive_group(required=True)
    flow.add_argument("--no-wait", action="store_true", help="Start device auth and exit")
    flow.add_argument("--resume", action="store_true", help="Finish pending authorization after approval")
    flow.add_argument("--device-code", default=None, help=argparse.SUPPRESS)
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
    dq.add_argument("--device", required=True)
    dq.add_argument("--confirm-text-only", action="store_true", required=True)
    dq.add_argument("--wait", action="store_true")
    dq.add_argument("--timeout", type=int, default=600)
    dq.add_argument("--interval", type=float, default=5.0)
    dq.set_defaults(func=cmd_detect)

    di = sub.add_parser(
        "detect-images",
        help="Object detection with labeled images (framework 5; >=10 images)",
    )
    di.add_argument("--prompt", required=True, help="object class name (not pure digits)")
    detection_input = di.add_mutually_exclusive_group(required=True)
    detection_input.add_argument("--dir", help="Annotated collection or flat folder with box sidecars")
    detection_input.add_argument("--data-json", help="Prebuilt Console detection JSON")
    di.add_argument("--device", required=True)
    di.add_argument("--check-only", action="store_true", help="Validate without login or upload")
    di.add_argument("--max-images", type=int, default=None)
    di.add_argument("--wait", action="store_true")
    di.add_argument("--timeout", type=int, default=1800)
    di.add_argument("--interval", type=float, default=5.0)
    di.set_defaults(func=cmd_detect)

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
    cr.add_argument("--device", default="40")
    cr.add_argument("--check-only", action="store_true")
    cr.set_defaults(func=cmd_classify_recamera)

    source = cr.add_mutually_exclusive_group(required=True)
    source.add_argument("--dir", help="Dataset root with class subdirectories")
    source.add_argument("--data-json", help="Prebuilt data_json path")
    cr.add_argument("--epochs", type=int, default=50)
    cr.add_argument("--batch-size", type=int, default=16)
    cr.add_argument("--learning-rate", type=float, default=0.001)
    cr.add_argument("--max-per-class", type=int)
    cr.add_argument("--wait", action="store_true")
    cr.add_argument("--timeout", type=int, default=1800)
    cr.add_argument("--interval", type=float, default=5.0)

    convert = sub.add_parser("convert-watcher", help="Validate or upload a browser-trained Watcher classifier")
    convert.add_argument("--dir", required=True)
    mode = convert.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check-only", action="store_true")
    mode.add_argument("--confirm-upload", action="store_true", help="Send model and labeled images to SenseCraft")
    convert.add_argument("--wait", action="store_true")
    convert.add_argument("--timeout", type=int, default=1800)
    convert.add_argument("--interval", type=float, default=5.0)
    convert.set_defaults(func=cmd_convert_watcher)

    metrics = sub.add_parser("metrics", help="Get reCamera classification validation metrics")
    metrics.add_argument("--model-id", required=True)
    metrics.set_defaults(func=cmd_metrics)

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

    save = sub.add_parser("save", help="Save a finished model to the user's SenseCraft model library")
    save.add_argument("--model-id", required=True, help="Finished training or conversion job id")
    save.add_argument("--device", required=True)
    save.add_argument("--framework", required=True)
    save.add_argument("--name", required=True)
    save.add_argument("--description", help="Defaults to task, device and labels")
    save.add_argument("--dir", help="Collection folder whose plan gives the label order")
    save.add_argument("--cover", help="Cover image path; defaults to the first photo in --dir")
    save.add_argument("--label", action="append", help="Label in index order; repeat")
    save.add_argument("--confirm-save", action="store_true", help="Without it, only print the details")
    save.set_defaults(func=cmd_save)

    deploy = sub.add_parser("deploy-watcher", help="Download a saved model and flash it to a confirmed Watcher")
    deploy.add_argument("--saved-id", required=True, help="saved_model_id returned by save")
    deploy.add_argument("--port", required=True, help="Confirmed Watcher Himax serial port")
    deploy.add_argument("--confirm-flash", action="store_true", help="Without it, only print the plan")
    deploy.set_defaults(func=cmd_deploy_watcher)

    serve = sub.add_parser("collect-serve", help="Preview and collect images in a local dataset")
    serve.add_argument("--host", choices=("127.0.0.1", "localhost"), default="127.0.0.1")
    serve.add_argument("--port", type=int, default=8765)
    serve.add_argument("--dataset-dir", help="Private dataset root; defaults to a new temporary directory")
    serve.add_argument("--group", action="append", help="Planned group folder; repeat for each group")
    serve.add_argument("--goal", type=int, help="Planned photos per group")
    serve.add_argument("--source", choices=("computer", "device", "files"))
    serve.add_argument("--task", choices=("classification", "detection"))
    serve.add_argument("--device", help="Deployment target, independent of camera source")
    serve.add_argument("--himax-port", help="Confirmed Watcher Himax serial port for the live picture")
    serve.add_argument("--lang", choices=tuple(HTML_LANG), help="Page language; match the user's language")
    serve.set_defaults(func=cmd_collect_serve)

    record = sub.add_parser("collect-record", help="Start or stop continuous capture on the collection page")
    record_mode = record.add_mutually_exclusive_group(required=True)
    record_mode.add_argument("--on", action="store_true")
    record_mode.add_argument("--off", dest="on", action="store_false")
    record.add_argument("--dataset-dir", required=True)
    record.add_argument("--group", required=True)
    record.set_defaults(func=cmd_collect_record, on=False)

    select = sub.add_parser("collect-select", help="Focus the next group in the collection page")
    select.set_defaults(func=cmd_collect_select)
    capture = sub.add_parser("capture-watcher", help="Capture a batch from a confirmed Watcher Himax port")
    capture.add_argument("--port", required=True)
    capture.add_argument("--confirm-device", action="store_true", required=True)
    capture.add_argument("--count", type=int, default=1)
    capture.add_argument("--interval", type=float, default=1.0)
    capture.set_defaults(func=cmd_capture_watcher)
    for command in (select, capture):
        command.add_argument("--dataset-dir", required=True)
        command.add_argument("--group", required=True)

    return p


def main(argv: Optional[List[str]] = None) -> None:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        args.func(args)
    except (ValueError, OSError) as exc:
        _die(str(exc))


if __name__ == "__main__":
    main()

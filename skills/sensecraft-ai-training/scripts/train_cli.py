#!/usr/bin/env python3
"""SenseCraft AI training CLI. Optional image, serial and TFJS runtimes are loaded on demand."""

from __future__ import annotations

import argparse
import base64
import hashlib
import html
import io
import json
import math
import mimetypes
import os
import re
import struct
import subprocess
import sys
import tempfile
import time
import uuid
import wave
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
BROWSER_CLASSIFY_DEVICES = (32, 36, 37, 41, 53)
# Console audioClassification.vue device selector.
AUDIO_DEVICES = (32, 52, 53)
# 53 resolves through user/get_constant device_type_array (uniform_type 53); "53" is the fallback.
ADAPTEDS = {32: ["7"], 52: ["16"], 40: ["13"], 36: ["11", "12", "14"],
            37: ["11", "12", "14"], 41: ["11", "12", "14"], 53: ["53"]}
DEVICE_NAMES = {32: "XIAO ESP32S3 Sense", 36: "Grove Vision AI V2", 37: "SenseCAP Watcher",
                40: "reCamera", 41: "SenseCAP A1102", 52: "ReSpeaker", 53: "reCamera Pro"}
# Console recamera/index.vue: USB network address of a reCamera.
RECAMERA_USB_IP = "192.168.42.1"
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
    "respeaker": 52,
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


def _auth_headers(creds: Dict[str, Any], bearer: bool = False) -> Dict[str, str]:
    # audioModelExport.authorizationHeader: the reCamera Pro model upload uses a Bearer token.
    token = str(creds["token"])
    if bearer and not token.lower().startswith("bearer "):
        token = f"Bearer {token}"
    return {"Authorization": token}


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


def _authorized_request(creds, method, url, *, timeout, data=None, content_type=None, bearer=False):
    headers = _auth_headers(creds, bearer)
    if content_type:
        headers["Content-Type"] = content_type
    result = _request(method, url, headers=headers, timeout=timeout, data=data)
    if str(result.get("code")) in AUTH_ERRORS and _refresh(creds):
        headers.update(_auth_headers(creds, bearer))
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


def _pending_auth_url() -> Optional[str]:
    """Approval link of an unexpired Device Flow; the device code stays in the private file."""
    try:
        pending = json.loads(PENDING_DEVICE_FILE.read_text(encoding="utf-8"))
        expires = int(pending.get("created_at") or 0) + int(pending.get("expires_in") or 900)
    except (OSError, ValueError, TypeError, AttributeError):
        return None
    url = pending.get("verification_url")
    return url if isinstance(url, str) and url.startswith("https://") and time.time() < expires else None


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
    bearer: bool = False,
) -> Dict[str, Any]:
    train_api = creds.get("train_api") or DEFAULT_TRAIN_API
    body, ctype = _multipart(fields, files)
    url = _join(train_api, path)
    if query:
        url += "?" + urlencode(query)
    return _authorized_request(creds, "POST", url, data=body, content_type=ctype, timeout=300, bearer=bearer)


def cmd_records(args: argparse.Namespace) -> None:
    creds = _load_creds()
    fw = args.framework or "1,3,5,7,11"
    devices = args.device or "36,41,37,32,40,52,53"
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


def browser_input(root):
    plan = dataset.read_plan(root)
    if not plan or plan.get("task") != "classification" or plan.get("device") not in BROWSER_CLASSIFY_DEVICES:
        raise ValueError("Expected a browser classification collection (Watcher, Grove Vision AI V2, A1102, "
                         "XIAO ESP32S3 Sense or reCamera Pro).")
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


def _convert_audio(args: argparse.Namespace, root: Path) -> None:
    import audio_data

    path = root / audio_data.MODEL_FILE
    if not path.is_file():
        _die("Train the sound classifier in the local collection page first.")
    model = json.loads(path.read_text(encoding="utf-8"))
    plan, groups, found, weights = audio_data.validate_model(model, root)
    audio_data.check_counts(groups, found)
    device = plan.get("device")
    if device not in AUDIO_DEVICES:
        _die("Sound classification targets XIAO ESP32S3 Sense, ReSpeaker or reCamera Pro.")
    details = {"classes": groups, "samples": {g: len(found[g]) for g in groups}, "validation": model["validation"]}
    if args.check_only:
        _print({"ok": True, **details})
        return
    creds = _load_creds()
    suffix = f"{creds['user_id']}-{uuid.uuid4().hex}"
    topology = model["topology"]
    if device == 53:
        # audioModelExport.buildTfjsModelTripleFiles: background noise keeps its internal label.
        tfjs = str(model.get("tfjsVersion") or "1.3.1")
        export = [audio_data.NOISE_LABEL] + groups[1:]
        model_json = {
            "modelTopology": topology["modelTopology"],
            "weightsManifest": [{"paths": ["model.weights.bin"], "weights": topology["weightsManifest"][0]["weights"]}],
            "format": "layers-model",
            "generatedBy": f"TensorFlow.js tfjs-layers v{tfjs}",
            "convertedBy": None,
        }
        files = [
            ("model.json", "model.json", json.dumps(model_json, indent=2).encode(), "application/json"),
            ("model.weights.bin", "model.weights.bin", weights, "application/octet-stream"),
            ("metadata.json", "metadata.json",
             json.dumps(audio_data.tfjs_metadata(export, tfjs), indent=2).encode(), "application/json"),
        ]
    else:
        files = [
            ("model.json", "model.json", json.dumps(topology).encode(), "application/json"),
            ("model.weights.bin", "model.weights.bin", weights, "application/octet-stream"),
        ]
    uploaded = _train_post_multipart(creds, f"v1/api/upload_model/sensecraft-model-{suffix}", [], files,
                                     bearer=device == 53)
    if not _service_ok(uploaded):
        _die("Model upload failed: "
             f"{uploaded.get('code')} {uploaded.get('msg') or uploaded.get('message')}. Conversion was not submitted.")
    data, wav_zip = audio_data.convert_payload(creds["user_id"], groups, found, model)
    framework = FRAMEWORK["audio"]
    fields = [("framework_type", framework), ("device_type", device)]
    resp = _train_post_multipart(
        creds, "v1/api/convert_by_json", fields,
        [("file", f"sensecraft-audio-tf-{suffix}.json", json.dumps(data).encode(), "application/json"),
         ("rawData_zip", f"audio-samples-{suffix}.zip", wav_zip, "application/zip")],
        query={"user_id": creds["user_id"], "appid": creds.get("appid") or DEFAULT_APPID, **dict(fields)},
    )
    _finish_job(args, creds, resp, device, framework, upload=uploaded.get("message"), **details)


def cmd_convert_browser(args: argparse.Namespace) -> None:
    root = Path(args.dir)
    plan = dataset.read_plan(root)
    if plan and plan.get("task") == "audio":
        return _convert_audio(args, root)
    payload = browser_input(root)
    path = root / browser_training.MODEL_FILE
    if not path.is_file():
        _die("Train the classifier in the local collection page first.")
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
        _die("Saving is supported for Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense, "
             "ReSpeaker, reCamera and reCamera Pro.")
    task = _task_for(framework)
    if task == 6 and device not in AUDIO_DEVICES:
        _die("Sound models are saved for XIAO ESP32S3 Sense, ReSpeaker or reCamera Pro.")
    labels = [x.strip() for x in args.label or [] if x.strip()]
    root = Path(args.dir) if args.dir else None
    if root:
        plan = dataset.read_plan(root)
        if not plan:
            _die("No collection plan in --dir; pass --label in label-index order instead.")
        labels = list(plan["groups"])
    if not labels:
        _die("Labels are required, in the same order as the trained model.")
    counts = {}
    if root:
        import audio_data

        count = (lambda f: len(audio_data.samples(f))) if task == 6 else (lambda f: len(dataset.photos(f)))
        for label in labels:
            if (root / label).is_dir():
                counts[label] = count(root / label)
    name = (args.name or "").strip()
    if not name or len(name) > MODEL_NAME_MAX:
        _die(f"Model name must be 1-{MODEL_NAME_MAX} characters.")
    kind = {1: "Object detection", 2: "Image classification", 6: "Sound classification"}[task]
    description = (args.description or "").strip() or (
        f"{kind} for {DEVICE_NAMES[device]}. Labels: {', '.join(labels)}. "
        f"Trained with SenseCraft AI training (job {args.model_id})."
    )
    if len(description) > DESCRIPTION_MAX:
        _die(f"Description must be at most {DESCRIPTION_MAX} characters.")
    # Console trainModelSaveUtils resolveTrainModelFormat / resolveTrainModelPrecision.
    if device == 53:
        fmt = "ALPKG or TFJS ZIP (from the converted file)" if task == 6 else "RKNN"
    else:
        fmt = "cvimodel" if device == 40 else "TFLite"
    return {
        "name": name,
        "description": description,
        "labels": labels,
        "task": kind,
        "target_device": DEVICE_NAMES[device],
        "device_type": device,
        "format": fmt,
        "precision": "FLOAT32" if device == 53 and task == 6 else "INT8",
        "version": "1.0.0",
        "visibility": "private (only your account)",
        "training_job_id": args.model_id,
        "_counts": counts,
        "_task": task,
        "_framework": framework,
    }


def _model_format(device: int, task: int, ext: str) -> int:
    if device == 53:
        if task != 6:
            return 6
        return 7 if ext == "alpkg" else 8
    return 5 if device == 40 else 2


def _adapteds(creds: Dict[str, Any], device: int) -> List[str]:
    """latestModel.vue getAdaptedsByDeviceType."""
    if device != 53:
        return ADAPTEDS[device]
    constants = _ai_get(creds, "user/get_constant", {})
    for item in ((constants.get("data") or {}).get("device_type_array") or []) if isinstance(
            constants.get("data"), dict) else []:
        if isinstance(item, dict) and str(item.get("uniform_type")) == "53" and item.get("id") is not None:
            return [str(item["id"])]
    return ADAPTEDS[53]


def _model_content(details: Dict[str, Any]) -> str:
    """Rich-text model details (Console `content`) generated from the save details."""
    esc = html.escape
    sound = details["_task"] == 6
    items = []
    for label in details["labels"]:
        count = (details.get("_counts") or {}).get(label)
        unit = "1-second sound samples" if sound else "training photos"
        suffix = f" ({count} {unit})" if count else ""
        items.append(f"<li><strong>{esc(label)}</strong>{esc(suffix)}</li>")
    device = esc(details["target_device"])
    usage = (f"<p>Run it on the {device} microphone. The model listens in 1-second windows and reports "
             "the label above with the highest score; Background Noise means none of the sounds was heard. "
             if sound else
             f"<p>Point the {device} camera at the scene. The model reports the label above with the "
             "highest score; ")
    return (
        f"<p>{esc(details['description'])}</p>"
        "<h3>Labels</h3>"
        f"<ul>{''.join(items)}</ul>"
        "<h3>Model details</h3>"
        "<ul>"
        f"<li>Task: {esc(details['task'])}</li>"
        f"<li>Target device: {device}</li>"
        f"<li>Format: {esc(details['format'])} ({esc(details['precision'])})</li>"
        f"<li>Version: {esc(details['version'])}</li>"
        f"<li>Training job: {esc(str(details['training_job_id']))}</li>"
        "</ul>"
        "<h3>How to use</h3>"
        f"{usage}deploy it from the training assistant to run it on the device.</p>"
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


def _pick_cover(args: argparse.Namespace, details: Dict[str, Any]) -> Optional[Path]:
    if args.cover:
        p = Path(args.cover)
        if not p.is_file():
            _die(f"Cover image not found: {p}")
        return p
    if not args.dir:
        return None
    root = Path(args.dir)
    if details["_task"] == 6:
        import audio_data

        # A target sound, not background noise, makes the clearer waveform cover.
        for label in details["labels"][1:] + details["labels"][:1]:
            if (root / label).is_dir():
                found = audio_data.samples(root / label)
                if found:
                    cover = Path(tempfile.mkstemp(prefix="sensecraft-cover-", suffix=".jpg")[1])
                    cover.write_bytes(audio_data.waveform_cover(found[0]))
                    return cover
        return None
    for label in details["labels"]:
        photos = dataset.photos(root / label)
        if photos:
            return photos[0]
    return None


def cmd_save(args: argparse.Namespace) -> None:
    details = _save_details(args)
    cover_path = _pick_cover(args, details)
    if not args.confirm_save:
        _print({"ok": True, "confirm_required": True, "model": _public(details),
                "cover": str(cover_path) if cover_path else None})
        return
    creds = _load_creds()
    device, model_id, task = details["device_type"], args.model_id, details["_task"]
    raw = _fetch_train_model(creds, model_id, device)
    ext = ""
    if device == 53:
        # downloadAndUploadTrainModelFile: reCamera Pro keeps the converted file extension.
        info = _train_get(creds, "v1/api/get_model_info", {
            "user_id": creds["user_id"], "model_id": model_id, "device_type": device,
            "framework_type": details["_framework"]})
        data = info.get("data") if isinstance(info.get("data"), dict) else {}
        ext = str(data.get("display_ext") or "").strip().lstrip(".").lower()
        if not ext and task == 6:
            import audio_data

            ext = "alpkg" if audio_data.is_alpkg(raw) else "zip"
        ext = ext or "rknn"
        details["format"] = {"rknn": "RKNN", "alpkg": "ALPKG", "zip": "TFJS ZIP"}.get(ext, ext.upper())
    # Console trainModelSaveUtils.downloadAndUploadTrainModelFile: store the file, then create_model.
    file_name = f"{model_id}.{ext}" if device == 53 else f"{model_id}_vela.tflite"
    slot = _ai_get(creds, "user/acquire_file_url", {"file_name": file_name, "file_type": 2})
    data = slot.get("data") or {}
    if slot.get("code") not in (0, "0") or not data.get("upload_url") or not data.get("file_url"):
        _die(f"Could not get a storage slot: {slot.get('code')} {slot.get('msg')}")
    try:
        with urlopen(Request(data["upload_url"], data=raw, method="PUT",
                             headers={"Content-Type": "application/octet-stream"}), timeout=300):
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
        "adapteds": _adapteds(creds, device),
        "pic_url": pic_url,
        "task": task,
        "labels": [{"object_id": i, "object_name": n} for i, n in enumerate(details["labels"])],
        "file_url": data["file_url"],
        "version": details["version"],
        "checksum": hashlib.md5(raw).hexdigest(),
        "be_public": 0,
        "precision": "3" if device == 53 and task == 6 else "1",
        "scenario": "1",
        "model_format": _model_format(device, task, ext),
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


def _saved_model(creds: Dict[str, Any], saved_id: str) -> Tuple[Dict[str, Any], Dict[str, Any], str]:
    """Console deploy getModelFile: library model detail plus apply_model snapshot and file URL."""
    view = _ai_get(creds, "model/view_model", {"model_id": saved_id})
    detail = view.get("data") if view.get("code") in (0, "0") else None
    if not isinstance(detail, dict):
        _die(f"Saved model not found: {view.get('code')} {view.get('msg')}")
    applied = _ai_get(creds, "model/apply_model", {"model_id": saved_id})
    try:
        snapshot = json.loads((applied.get("data") or {}).get("model_snapshot") or "")
        url = str(snapshot["arguments"]["url"]).strip().split("?timestamp=")[0]
    except (TypeError, ValueError, KeyError, AttributeError):
        _die(f"Saved model file is not available: {applied.get('code')} {applied.get('msg')}")
    return detail, snapshot, url


def _adapted_to(detail: Dict[str, Any], device: int, creds: Dict[str, Any]) -> bool:
    adapted = {str(x.get("id") if isinstance(x, dict) else x) for x in detail.get("adapteds") or []}
    return not adapted or bool(adapted & set(_adapteds(creds, device)))


def _deploy_file_name(name: str, ext: str) -> str:
    """recameraProModelDeploy.buildDeployFileName."""
    base = re.sub(r"\.(rknn|alpkg|zip|tflite|tfjs|onnx|pt|pth|bin|cvimodel|engine|h5|pb|param)$", "",
                  str(name or "").strip(), flags=re.I)
    base = re.sub(r"[^A-Za-z0-9_\u4e00-\u9fa5.-]+", "_", base)
    base = re.sub(r"_{2,}", "_", base)
    base = re.sub(r"[._-]+$", "", re.sub(r"^[._-]+", "", base))[:120]
    return f"{base}{ext}" if base else f"model{ext}"


def _device_origin(value: str) -> str:
    """rc2ModelDeploy.normalizeDeviceOrigin."""
    candidate = str(value or "").strip()
    if not candidate:
        _die("Give the reCamera Pro address with --ip.")
    if not re.match(r"^https?://", candidate, re.I):
        candidate = f"http://{candidate}"
    parts = urlsplit(candidate)
    if parts.scheme not in ("http", "https") or not parts.hostname or parts.username or parts.password:
        _die("Invalid reCamera Pro address.")
    return f"{parts.scheme}://{parts.netloc}"


def _deploy_recamera(args: argparse.Namespace) -> None:
    import webbrowser

    # CreateApplicationDialog.gotoWorkspace: train job -> action=train, library model -> action=model.
    ip = (args.ip or RECAMERA_USB_IP).strip()
    if not re.fullmatch(r"(25[0-5]|2[0-4]\d|1\d{2}|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d{2}|[1-9]?\d)){3}", ip):
        _die("Give the reCamera IPv4 address with --ip.")
    if bool(args.model_id) == bool(args.saved_id):
        _die("Pass either --model-id (training job) or --saved-id (saved model) for reCamera.")
    creds = _load_creds()
    action, model_id = ("train", args.model_id) if args.model_id else ("model", args.saved_id)
    name = args.name or ""
    if args.saved_id:
        view = _ai_get(creds, "model/view_model", {"model_id": args.saved_id})
        if view.get("code") not in (0, "0") or not isinstance(view.get("data"), dict):
            _die(f"Saved model not found: {view.get('code')} {view.get('msg')}")
        name = name or view["data"].get("name") or ""
    summary = {"target_device": DEVICE_NAMES[40], "ip": ip, "action": action, "model_id": model_id, "name": name}
    if not args.confirm_open:
        _print({"ok": True, "confirm_required": True, "deploy": summary})
        return
    url = (f"http://{ip}/#/workspace?token={creds['token']}&refresh_token={creds.get('refresh_token') or ''}"
           f"&action={action}&model_id={model_id}")
    if name:
        url += "&model_name=" + quote(name, safe="")
    # The URL carries the session token; open it without printing it.
    opened = webbrowser.open(url, new=2)
    _print({"ok": bool(opened), "deploy": summary, "opened": bool(opened),
            "next": "Finish deployment in the reCamera workspace tab."})
    if not opened:
        raise SystemExit(1)


def _deploy_recamera_pro(args: argparse.Namespace) -> None:
    import audio_data
    import webbrowser

    if not args.saved_id:
        _die("Pass --saved-id for reCamera Pro.")
    origin = _device_origin(args.ip or "")
    creds = _load_creds()
    detail, snapshot, url = _saved_model(creds, args.saved_id)
    if not _adapted_to(detail, 53, creds):
        _die("This saved model is not for reCamera Pro.")
    task = int(detail.get("task") or snapshot.get("task") or 0)
    if task not in (2, 6):
        _die("reCamera Pro deployment here supports image and sound classification models.")
    classes = [str(x.get("object_name")).strip() for x in detail.get("labels") or []
               if isinstance(x, dict) and str(x.get("object_name") or "").strip()]
    if not classes:
        _die("The saved model has no labels.")
    name = str(detail.get("name") or "model")
    kind = "alpkg" if task == 6 else "rknn"
    file_name = _deploy_file_name(name, f".{kind}")
    summary = {"target_device": DEVICE_NAMES[53], "device": origin, "saved_model_id": args.saved_id,
               "name": name, "labels": classes, "file": file_name}
    if not args.confirm_deploy:
        _print({"ok": True, "confirm_required": True, "deploy": summary})
        return
    raw = _fetch_bytes(url)
    if task == 6:
        # deployAlpkgModel: model_format 7 is ALPKG, 8 a TFJS ZIP that is wrapped first.
        fmt = int(detail.get("model_format") or snapshot.get("model_format") or 0)
        alpkg = fmt == 7 or (fmt != 8 and audio_data.is_alpkg(raw))
        raw = audio_data.rename_alpkg(raw, name) if alpkg else audio_data.tfjs_zip_to_alpkg(raw, name)
        plan = {"kind": "alpkg"}
    else:
        if not raw or len(raw) > 500 * 1024 * 1024:
            _die("The saved RKNN model file is empty or too large.")
        plan = {"kind": "rknn", "modelConfig": {"algorithm": "classify", "classes": classes, "task": 2,
                                                "ai_framework": "", "attr": {"conf": 0, "iou": 0}}}
    plan.update({"origin": origin, "fileName": file_name, "name": name, "classes": classes})
    result = _serve_deploy_page(plan, raw, args.lang, args.timeout, webbrowser)
    test_page = f"{origin}/ai-inference" if kind == "rknn" else f"{origin}/extension/acousticslab/workspaces"
    _print({"ok": bool(result.get("ok")), "deploy": summary, "result": result,
            "device_test_page": test_page if result.get("ok") else None,
            "next": "The device tab shows the model's live results; ask the user to test the targets there."
                    if result.get("ok") else None})
    if not result.get("ok"):
        raise SystemExit(1)


def _serve_deploy_page(plan: Dict[str, Any], raw: bytes, lang: Optional[str], timeout: int, browser) -> Dict[str, Any]:
    """Local page that opens the device tab on a user click and hands the model over postMessage."""
    assets = Path(__file__).resolve().parent.parent / "assets" / "collect"
    lang = lang if lang in HTML_LANG else "en"
    done = Event()
    outcome: Dict[str, Any] = {"ok": False, "error": "Deployment was not finished in the browser."}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args: Any) -> None:
            pass

        def reply(self, data: bytes, mime: str, status: int = 200) -> None:
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Content-Security-Policy", "default-src 'self'; frame-ancestors 'none'")
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self) -> None:
            if self.headers.get("Host") != address:
                return self.send_error(403)
            route = urlsplit(self.path).path
            if route in ("/", "/deploy.js", "/i18n.js", "/collect.css", "/logo.svg"):
                asset = assets / ("deploy.html" if route == "/" else route[1:])
                data = asset.read_bytes()
                if route == "/":
                    data = data.replace(b'<html lang="en">', f'<html lang="{HTML_LANG[lang]}">'.encode(), 1)
                return self.reply(data, mimetypes.guess_type(asset.name)[0] or "text/plain")
            if route == "/plan":
                return self.reply(json.dumps(plan).encode(), "application/json")
            if route == "/model":
                return self.reply(raw, "application/octet-stream")
            self.send_error(404)

        def do_POST(self) -> None:
            if self.headers.get("Host") != address or self.headers.get("Origin") != f"http://{address}":
                return self.send_error(403)
            if self.path != "/result":
                return self.send_error(404)
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 64 * 1024:
                return self.send_error(413)
            try:
                result = json.loads(self.rfile.read(length))
            except ValueError:
                return self.send_error(400)
            outcome.clear()
            outcome.update({"ok": result.get("ok") is True, "summary": result.get("summary"),
                            "error": None if result.get("ok") is True else str(result.get("error") or "failed")})
            if outcome["ok"]:
                done.set()
            else:
                print(json.dumps({"deploy_attempt": "failed", "error": outcome["error"]}), file=sys.stderr, flush=True)
            self.reply(b"{}", "application/json")

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        address = f"127.0.0.1:{server.server_port}"
        Thread(target=server.serve_forever, daemon=True).start()
        page = f"http://{address}/"
        print(json.dumps({"deploy_page": page, "next": "Click Deploy in the page."}), file=sys.stderr, flush=True)
        browser.open(page, new=2)
        done.wait(max(60, timeout))
        server.shutdown()
    return dict(outcome)


def cmd_deploy(args: argparse.Namespace) -> None:
    import sscma_flash
    import sscma_serial

    device = _resolve_device(args.device)
    if device == 40:
        return _deploy_recamera(args)
    if device == 53:
        return _deploy_recamera_pro(args)
    if device not in sscma_serial.PROFILES:
        _die("Deployment supports Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense, ReSpeaker, "
             "reCamera and reCamera Pro.")
    if not args.saved_id or not args.port:
        _die("Pass --saved-id and the confirmed --port.")
    creds = _load_creds()
    # Console sscma deploy.vue deployFn -> getModelFile -> getFile: library model by saved id.
    detail, snapshot, url = _saved_model(creds, args.saved_id)
    if not _adapted_to(detail, device, creds):
        _die(f"This saved model is not for {DEVICE_NAMES[device]}.")
    task = int(detail.get("task") or 0)
    if task == 6 and device not in (32, 52):
        _die("Sound models deploy to XIAO ESP32S3 Sense or ReSpeaker.")
    if task != 6 and device == 52:
        _die("ReSpeaker runs sound models only.")
    classes = [x.get("object_name") for x in detail.get("labels") or []]
    summary = {"saved_model_id": args.saved_id, "name": detail.get("name"), "labels": classes,
               "target_device": DEVICE_NAMES[device], "port": args.port}
    try:
        plan = sscma_flash.inspect(device, args.port, task)
    except (ValueError, OSError) as e:
        _die(str(e))
    summary["firmware"] = plan
    running = plan.get("running_model") or {}
    if running and str(running.get("model_id")) == str(snapshot.get("model_id")) and \
            str(running.get("version")) == str(snapshot.get("version")):
        _print({"ok": True, "already_running": True, "deploy": summary,
                "next": "The device already runs this model and version; nothing was written."
                        + ("" if args.no_preview else " The device test page opens in the browser.")})
        if not args.no_preview:
            _serve_device_preview(device, args.port, "audio" if task == 6 else "image", classes,
                                  args.lang, args.preview_minutes)
        return
    if not args.confirm_flash:
        _print({"ok": True, "confirm_required": True, "deploy": summary,
                "firmware_update_required": bool(plan.get("firmware_update"))})
        return
    if plan.get("firmware_update") and not args.allow_firmware_update:
        _die("This deployment also updates the device firmware. Show the plan and rerun with "
             "--allow-firmware-update after the user agrees.")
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
        result = sscma_flash.deploy_model(device, args.port, raw, info, plan, progress)
    except (ValueError, OSError) as e:
        _die(str(e))
    _print({"ok": True, "deploy": summary, "bytes": len(raw), "device": result,
            "next": None if args.no_preview else "The device test page opens in the browser."})
    if not args.no_preview:
        _serve_device_preview(device, args.port, "audio" if task == 6 else "image", classes,
                              args.lang, args.preview_minutes)


def _serve_device_preview(device: int, port: str, task: str, labels: List[Any], lang: Optional[str],
                          minutes: float) -> None:
    """Local page with the deployed model's live on-device results until the time runs out or Ctrl-C."""
    import webbrowser
    from sscma_serial import FirmwareRequired, PreviewSession

    assets = Path(__file__).resolve().parent.parent / "assets" / "collect"
    lang = lang if lang in HTML_LANG else "en"
    lock = Lock()
    stop = Event()
    state: Dict[str, Any] = {"device": DEVICE_NAMES.get(device), "task": task,
                             "labels": [str(x) for x in labels or []], "seq": 0, "image": False, "boxes": [],
                             "classes": [], "scores": [], "below": False, "level": 0.0, "error": "", "firmware": None}
    frame = [b""]

    def worker() -> None:
        while not stop.is_set():
            try:
                with PreviewSession(device, port, task) as session:
                    with lock:
                        if not state["labels"]:
                            state["labels"] = [str(x) for x in session.info.get("classes") or []]
                    while not stop.is_set():
                        result = session.read()
                        with lock:
                            if "level" in result:
                                state["level"] = result["level"]
                            elif "scores" in result:
                                state.update(scores=result["scores"], below=result["below"])
                            else:
                                if result["image"]:
                                    frame[0] = result["image"]
                                state.update(image=bool(frame[0]), boxes=result["boxes"], classes=result["classes"])
                            state["seq"] += 1
                            state["error"] = ""
            except FirmwareRequired as exc:
                with lock:
                    state.update(firmware={"reason": exc.reason, "task": exc.task}, error=str(exc))
                print(json.dumps({"firmware_required": {"device": DEVICE_NAMES.get(device), "port": port,
                                                        "reason": exc.reason, "task": exc.task},
                                  "next": "Run flash-firmware, then deploy again."}), file=sys.stderr, flush=True)
                return
            except Exception as exc:  # Keep retrying after unplug or serial noise; the page shows a hint.
                with lock:
                    state["error"] = str(exc) or "Device error."
                stop.wait(2)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args: Any) -> None:
            pass

        def reply(self, data: bytes, mime: str, status: int = 200) -> None:
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Content-Security-Policy", "default-src 'self'; frame-ancestors 'none'")
            self.end_headers()
            try:
                self.wfile.write(data)
            except ConnectionError:
                pass

        def do_GET(self) -> None:
            if self.headers.get("Host") != address:
                return self.send_error(403)
            route = urlsplit(self.path).path
            if route in ("/", "/device.js", "/i18n.js", "/collect.css", "/logo.svg"):
                asset = assets / ("device.html" if route == "/" else route[1:])
                data = asset.read_bytes()
                if route == "/":
                    data = data.replace(b'<html lang="en">', f'<html lang="{HTML_LANG[lang]}">'.encode(), 1)
                return self.reply(data, mimetypes.guess_type(asset.name)[0] or "text/plain")
            if route == "/state":
                with lock:
                    data = json.dumps(state).encode()
                return self.reply(data, "application/json")
            if route == "/frame.jpg":
                with lock:
                    jpeg = frame[0]
                return self.reply(jpeg, "image/jpeg") if jpeg else self.send_error(404)
            self.send_error(404)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        address = f"127.0.0.1:{server.server_port}"
        Thread(target=server.serve_forever, daemon=True).start()
        thread = Thread(target=worker, daemon=True)
        thread.start()
        page = f"http://{address}/"
        print(json.dumps({"device_test_page": page, "minutes": minutes,
                          "next": "Ask the user to try the targets in front of the device and read the results."}),
              file=sys.stderr, flush=True)
        webbrowser.open(page, new=2)
        try:
            stop.wait(max(1.0, minutes * 60))
        except KeyboardInterrupt:
            pass
        stop.set()
        thread.join(5)
        server.shutdown()


def cmd_device_preview(args: argparse.Namespace) -> None:
    import sscma_serial

    device = _resolve_device(args.device)
    if device not in sscma_serial.PROFILES:
        _die("The device test page supports Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense and ReSpeaker.")
    task = "audio" if device == 52 else args.task
    _serve_device_preview(device, args.port, task, [], args.lang, args.minutes)


def cmd_flash_firmware(args: argparse.Namespace) -> None:
    import sscma_flash
    import sscma_serial

    device = _resolve_device(args.device)
    if device not in sscma_serial.PROFILES:
        _die("Firmware flashing supports Watcher, Grove Vision AI V2, A1102, XIAO ESP32S3 Sense and ReSpeaker.")
    task = "audio" if device == 52 else args.task
    code = 6 if task == "audio" else 2
    plan = sscma_flash.inspect(device, args.port, code, for_deploy=False)
    summary = {"target_device": DEVICE_NAMES[device], "port": args.port, "task": task,
               "firmware": plan.get("firmware"), "sensecraft_firmware": plan.get("sensecraft_firmware"),
               "firmware_update": plan.get("firmware_update")}
    if not plan.get("firmware_update"):
        _print({"ok": True, "up_to_date": True, "flash": summary,
                "next": "The device already runs current SenseCraft firmware; nothing was written."})
        return
    if not args.confirm_flash:
        _print({"ok": True, "confirm_required": True, "flash": summary,
                "next": "Show this plan; rerun with --confirm-flash after the user agrees."})
        return
    last = [-1]

    def progress(block: int, total: int) -> None:
        step = block * 10 // max(1, total)
        if step != last[0]:
            last[0] = step
            print(f"flashing {step * 10}%", file=sys.stderr, flush=True)

    result = sscma_flash.flash_firmware(device, args.port, plan, code, progress)
    if args.dataset_dir:
        # Resumes a paused collect-serve live loop on this port.
        root = Path(args.dataset_dir).resolve()
        current = dataset.read_plan(root)
        if current:
            dataset.write_json(root / dataset.PLAN, {**current, "port": args.port, "firmware_flashed": time.time()})
    _print({"ok": True, "flash": summary, "device": result,
            "next": "Firmware is ready. Continue the collection or deployment."})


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


def _pixel_boxes(rects, size) -> List[Dict[str, Any]]:
    """Fraction-of-image boxes (0-1) to verified pixel boxes; estimating fractions needs no pixel counting."""
    if not isinstance(rects, list) or not rects:
        raise ValueError("Each annotated image needs at least one box.")
    pixels = []
    for box in rects:
        if not isinstance(box, dict):
            raise ValueError("Boxes require x, y, width and height fractions.")
        values = []
        for key in ("x", "y", "width", "height"):
            value = box.get(key)
            if type(value) not in (int, float) or not math.isfinite(value):
                raise ValueError("Boxes require finite x, y, width and height fractions.")
            values.append(float(value))
        x, y, w, h = values
        if x < 0 or y < 0 or w <= 0 or h <= 0 or x + w > 1 or y + h > 1:
            raise ValueError("Box fractions must lie inside the image.")
        px, py = round(x * size[0]), round(y * size[1])
        pw = max(1, min(size[0] - px, round(w * size[0])))
        ph = max(1, min(size[1] - py, round(h * size[1])))
        pixels.append({"x": px, "y": py, "width": pw, "height": ph})
    return dataset.check_boxes(pixels, size)


def _synth_image(rng: "random.Random", label: str, kind: str) -> Tuple[bytes, Optional[List[Dict[str, Any]]]]:
    """One program-drawn image (JPEG bytes, pixel box or None).

    Shapes and rendered text carry exact boxes, so detection data is labeled
    on creation. Synthetic images only supplement real photos: they teach a
    simple silhouette, not a real object's appearance.
    """
    from PIL import Image, ImageDraw, ImageFont

    width = rng.randint(384, 640)
    height = max(240, int(width * rng.uniform(0.6, 1.0)))
    base = Image.new("RGB", (width, height))
    scene = rng.choice(("solid", "gradient", "noise", "blocks"))
    top = tuple(rng.randint(90, 230) for _ in range(3))
    bottom = tuple(rng.randint(40, 180) for _ in range(3))
    if scene == "solid":
        base = Image.new("RGB", (width, height), top)
    elif scene == "gradient":
        for y in range(height):
            tint = tuple(int(top[c] + (bottom[c] - top[c]) * y / max(1, height - 1)) for c in range(3))
            ImageDraw.Draw(base).line([(0, y), (width, y)], fill=tint)
    elif scene == "noise":
        small = Image.effect_noise((max(8, width // 24), max(8, height // 24)), 40).convert("RGB")
        base = small.resize((width, height), Image.BILINEAR)
    else:
        draw = ImageDraw.Draw(base)
        draw.rectangle([0, 0, width, height], fill=top)
        for _ in range(rng.randint(5, 12)):
            x, y = rng.randint(-40, width), rng.randint(-30, height)
            draw.rectangle([x, y, x + rng.randint(60, 240), y + rng.randint(40, 160)],
                           fill=tuple(rng.randint(50, 230) for _ in range(3)))
    box = None
    if kind == "text":
        layer = Image.new("RGBA", (width, height), (0, 0, 0, 0))
        size_px = max(28, int(width * rng.uniform(0.10, 0.2)))
        try:
            font = ImageFont.load_default(size=size_px)
        except TypeError:  # Pillow without a resizable bundled font
            font = ImageFont.load_default()
            size_px = 12
        color = tuple(rng.randint(0, 255) for _ in range(3)) + (255,)
        draw = ImageDraw.Draw(layer)
        tw = draw.textlength(label, font=font)
        while tw > width * 0.86 and size_px > 16:
            size_px = max(16, int(size_px * width * 0.86 / tw) - 2)
            try:
                font = ImageFont.load_default(size=size_px)
            except TypeError:
                break
            tw = draw.textlength(label, font=font)
        draw.text(((width - tw) / 2, height * rng.uniform(0.3, 0.5)), label, font=font, fill=color)
        layer = layer.rotate(rng.uniform(-18, 18), resample=Image.BILINEAR, expand=False)
        alpha = layer.getchannel("A")
        if alpha.getbbox():
            base = Image.alpha_composite(base.convert("RGBA"), layer).convert("RGB")
            box = alpha.getbbox()
    else:
        draw = ImageDraw.Draw(base)
        cx, cy = width * rng.uniform(0.35, 0.65), height * rng.uniform(0.35, 0.62)
        w, h = width * rng.uniform(0.25, 0.55), height * rng.uniform(0.25, 0.5)
        fill = tuple(rng.randint(30, 240) for _ in range(3))
        def shape(points):
            style = rng.choice(("solid", "stripe", "checker"))
            draw.polygon(points, fill=fill)
            if style == "solid":
                return
            xs = [q[0] for q in points]; ys = [q[1] for q in points]
            clip = Image.new("L", (width, height), 0)
            ImageDraw.Draw(clip).polygon(points, fill=255)
            patch = Image.new("RGB", (width, height), fill)
            pd = ImageDraw.Draw(patch)
            step = max(10, int(min(w, h) / 3))
            for x in range(int(min(xs)), int(max(xs)) + 1, step * 2):
                pd.rectangle([x, int(min(ys)), x + step, int(max(ys))],
                             fill=tuple(max(0, c - 90) for c in fill))
            if style == "checker":
                for yy in range(int(min(ys)), int(max(ys)) + 1, step):
                    for xx in range(int(min(xs)), int(max(xs)) + 1, step):
                        if ((xx // step) + (yy // step)) % 2:
                            pd.rectangle([xx, yy, xx + step, yy + step], fill=tuple(max(0, c - 90) for c in fill))
            base.paste(patch, (0, 0), clip)

        kind_shape = rng.choice(("rect", "ellipse", "polygon"))
        if kind_shape == "rect":
            points = [(cx - w / 2, cy - h / 2), (cx + w / 2, cy - h / 2), (cx + w / 2, cy + h / 2), (cx - w / 2, cy + h / 2)]
            draw.rectangle([cx - w / 2 + 8, cy - h / 2 + 10, cx + w / 2 + 8, cy + h / 2 + 10], fill=(30, 30, 30))
            shape(points)
            box = (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)
        elif kind_shape == "ellipse":
            draw.ellipse([cx - w / 2 + 8, cy - h / 2 + 10, cx + w / 2 + 8, cy + h / 2 + 10], fill=(30, 30, 30))
            draw.ellipse([cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2], fill=fill)
            box = (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)
        else:
            pts = []
            for _ in range(rng.randint(5, 8)):
                ang = rng.uniform(0, 6.283)
                rad = rng.uniform(0.55, 1.0)
                pts.append((cx + w / 2 * rad * math.cos(ang), cy + h / 2 * rad * math.sin(ang)))
            shape(pts)
            xs = [q[0] for q in pts]; ys = [q[1] for q in pts]
            box = (min(xs), min(ys), max(xs), max(ys))
    out = io.BytesIO()
    base.save(out, "JPEG", quality=88)
    rects = None
    if box:
        x0, y0, x1, y1 = (int(max(0, min(width - 1, v))) for v in box)
        if x1 > x0 and y1 > y0:
            rects = [{"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}]
    return out.getvalue(), rects


def _synth_sound(rng: "random.Random", group: str, noise_group: str) -> List[float]:
    """One 1-second 44.1 kHz sample: room noise, or a simple pitched/knock sound over it."""
    import audio_data

    n = audio_data.SEGMENT
    def noise(amp):
        return [rng.uniform(-amp, amp) for _ in range(n)]

    if group == noise_group:
        level = rng.uniform(0.02, 0.12)
        out = noise(level)
        if rng.random() < 0.3:  # mains hum
            out = [v + 0.02 * math.sin(2 * math.pi * 50 * i / 44100) for i, v in enumerate(out)]
        return out
    base = noise(rng.uniform(0.01, 0.05))
    kind = rng.choice(("tone", "chirp", "knock", "buzz"))
    freq = rng.uniform(80, 1200)
    amp = rng.uniform(0.25, 0.7)
    signal = [0.0] * n
    if kind == "knock":
        start = int(n * rng.uniform(0.1, 0.6))
        burst = [rng.uniform(-1, 1) * math.exp(-i / rng.uniform(300, 2500)) for i in range(n - start)]
        signal[start:] = burst
        peak = max((abs(v) for v in signal), default=1) or 1
        signal = [v / peak * amp for v in signal]
    else:
        phase = 0.0
        slide = rng.uniform(0.7, 1.4) if kind == "chirp" else 1.0
        tremolo = rng.choice((8, 12, 20))
        for i in range(n):
            ratio = 1.0 + (slide - 1.0) * i / n
            phase += 2 * math.pi * freq * ratio / 44100
            if kind == "tone":
                v = math.sin(phase) + 0.4 * math.sin(2 * phase) + 0.15 * math.sin(3 * phase)
            elif kind == "buzz":
                v = (1.0 if math.sin(phase) >= 0 else -1.0) * 0.8 + 0.3 * math.sin(phase)
                v *= 0.6 + 0.4 * math.sin(2 * math.pi * tremolo * i / 44100)
            else:
                v = math.sin(phase)
            signal[i] = v * amp
        peak = max((abs(v) for v in signal), default=1) or 1
        signal = [v / peak * amp for v in signal]
    # soften a little at random, like a farther source
    if rng.random() < 0.5:
        smoothed, prev = [], 0.0
        alpha = rng.uniform(0.3, 0.8)
        for v in signal:
            prev = alpha * prev + (1 - alpha) * v
            smoothed.append(prev)
        signal = smoothed
    return [max(-1.0, min(1.0, a + b)) for a, b in zip(base, signal)]


def _collection_group(args, want_task=None) -> Tuple[Path, Dict[str, Any], str, List[str]]:
    root = Path(args.dataset_dir).resolve()
    plan = dataset.read_plan(root)
    if not plan:
        _die("Start a collection with collect-serve first, so the dataset has a plan.")
    if want_task and plan["task"] != want_task:
        _die(want_task_message(want_task, plan["task"]))
    if args.group not in plan["groups"]:
        _die("Unknown group in this collection plan.")
    (root / args.group).mkdir(parents=True, exist_ok=True)
    return root, plan, args.group, plan["groups"]


def want_task_message(want, got):
    return f"This dataset is a {got} collection; this command needs a {want} one."


def cmd_collect_synth(args: argparse.Namespace) -> None:
    import random as random_module

    root, plan, group, groups = _collection_group(args)
    if args.count < 1:
        _die("--count must be at least 1.")
    rng = random_module.Random(f"{args.seed}:{group}")
    saved = 0
    if plan["task"] == "audio":
        import audio_data

        for _ in range(args.count):
            audio_data.save_sample(root, groups, group, audio_data.to_wav(_synth_sound(rng, group, audio_data.NOISE_NAME)))
            saved += 1
        _print({"ok": True, "group": group, "saved": saved, "source": "synthetic",
                "next": "Synthetic sounds only supplement recordings; check levels in the page."})
        return
    boxed = 0
    for _ in range(args.count):
        raw, rects = _synth_image(rng, group, args.kind)
        path = dataset.save_photo(root, groups, group, raw)
        saved += 1
        if plan["task"] == "detection" and rects:
            dataset.save_boxes(path, rects)
            boxed += 1
    _print({"ok": True, "group": group, "saved": saved, "boxed": boxed, "source": "synthetic",
            "next": "Synthetic images only supplement real photos."})


def _web_audio_segments(raw: bytes) -> List[bytes]:
    """Downloaded audio bytes as 1-second training WAV segments (44.1 kHz mono).

    Plain WAV is read directly; other formats (Ogg, MP3, FLAC) are transcoded with
    ffmpeg when available. Partial trailing seconds are dropped.
    """
    import audio_data

    def decode_wave(data: bytes) -> Optional[Tuple[List[float], int]]:
        try:
            with wave.open(io.BytesIO(data), "rb") as w:
                channels, width, rate, frames = w.getnchannels(), w.getsampwidth(), w.getframerate(), w.getnframes()
                pcm = w.readframes(frames)
        except (wave.Error, EOFError):
            return None
        if width != 2 or channels < 1:
            return None
        values = struct.unpack(f"<{len(pcm) // 2}h", pcm[: len(pcm) - len(pcm) % 2])
        mono = [sum(values[i:i + channels]) / channels / 32768.0 for i in range(0, len(values) - channels + 1, channels)]
        return mono, rate

    decoded = decode_wave(raw)
    if decoded is None:
        with tempfile.TemporaryDirectory(prefix="sensecraft-webaudio-") as tmp:
            src, dst = Path(tmp, "in"), Path(tmp, "out.wav")
            src.write_bytes(raw)
            try:
                done = subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(src),
                                       "-ac", "1", "-ar", str(audio_data.SAMPLE_RATE), "-f", "wav", str(dst)],
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=180)
            except FileNotFoundError:
                _die("Web audio import needs ffmpeg to decode these files. Install ffmpeg and retry.")
            if done.returncode != 0:
                return []
            decoded = decode_wave(dst.read_bytes())
    if decoded is None:
        return []
    values, rate = decoded
    if rate != audio_data.SAMPLE_RATE:
        values = audio_data.resample(values, rate)
    segments = []
    for start in range(0, len(values) - audio_data.SEGMENT + 1, audio_data.SEGMENT):
        seg = values[start:start + audio_data.SEGMENT]
        peak = max((abs(v) for v in seg), default=0.0)
        if peak > 0.99:
            seg = [v * 0.9 / peak for v in seg]
        segments.append(audio_data.to_wav(seg))
    return segments


def _collect_web_audio(root: Path, plan: Dict[str, Any], group: str, groups: List[str],
                       args: argparse.Namespace) -> None:
    import audio_data

    query = (args.query or group).strip()
    seen = set()
    for existing in audio_data.samples(root / group):
        seen.add(hashlib.sha256(existing.read_bytes()).hexdigest())
    downloaded = skipped_invalid = skipped_duplicate = files_ok = 0
    offset = pages = 0
    while downloaded < args.count and pages < 10:
        pages += 1
        params = {"action": "query", "format": "json", "generator": "search",
                  "gsrsearch": f"{query} filetype:audio", "gsrnamespace": "6",
                  "gsrlimit": "20", "gsroffset": str(offset), "prop": "imageinfo",
                  "iiprop": "url|size|mime"}
        url = "https://commons.wikimedia.org/w/api.php?" + urlencode(params)
        try:
            with urlopen(Request(url, headers={"User-Agent": "SenseCraftTraining/1.0"}), timeout=30) as resp:
                data = json.loads(resp.read().decode("utf-8"))
        except (HTTPError, URLError, OSError, ValueError):
            _die("Could not search Wikimedia Commons. Check the network and retry.")
        for info in ((data.get("query") or {}).get("pages") or {}).values():
            if downloaded >= args.count:
                break
            sizes = (info.get("imageinfo") or [{}])[0]
            file_url = sizes.get("url")
            mime = str(sizes.get("mime") or "")
            suffix = Path(urlsplit(str(file_url)).path).suffix.lower()
            if (not file_url or not mime.startswith("audio/")
                    or suffix not in (".wav", ".ogg", ".oga", ".mp3", ".flac", ".opus", ".m4a")
                    or (sizes.get("size") or 0) > 64 * 1024 * 1024):
                skipped_invalid += 1
                continue
            try:
                with urlopen(Request(file_url, headers={"User-Agent": "SenseCraftTraining/1.0"}), timeout=60) as resp:
                    raw = resp.read()
            except (HTTPError, URLError, OSError):
                skipped_invalid += 1
                continue
            segments = _web_audio_segments(raw)
            if not segments:
                skipped_invalid += 1
                continue
            files_ok += 1
            for segment in segments:
                if downloaded >= args.count:
                    break
                digest = hashlib.sha256(segment).hexdigest()
                if digest in seen:
                    skipped_duplicate += 1
                    continue
                seen.add(digest)
                audio_data.save_sample(root, groups, group, segment)
                downloaded += 1
        continuation = data.get("continue") or {}
        if "gsroffset" not in continuation:
            break
        offset = int(continuation["gsroffset"])
    _print({"ok": downloaded > 0, "group": group, "query": query, "requested": args.count,
            "downloaded": downloaded, "files": files_ok, "skipped_invalid": skipped_invalid,
            "skipped_duplicate": skipped_duplicate, "source": "web",
            "next": "Recordings come from Wikimedia Commons; play samples in the page (rights stay with their authors)."})
    if not downloaded:
        raise SystemExit(1)


def cmd_collect_web(args: argparse.Namespace) -> None:
    root, plan, group, groups = _collection_group(args, want_task=None)
    if args.count < 1:
        _die("--count must be at least 1.")
    if plan["task"] == "audio":
        return _collect_web_audio(root, plan, group, groups, args)
    query = (args.query or group).strip()
    from PIL import Image, ImageOps

    downloaded = skipped_invalid = skipped_duplicate = 0
    offset = 0
    pages = 0
    while downloaded < args.count and pages < 10:
        pages += 1
        params = {"action": "query", "format": "json", "generator": "search",
                  "gsrsearch": f"{query} filetype:bitmap", "gsrnamespace": "6",
                  "gsrlimit": "50", "gsroffset": str(offset), "prop": "imageinfo",
                  "iiprop": "url|size", "iiurlwidth": "800"}
        url = "https://commons.wikimedia.org/w/api.php?" + urlencode(params)
        try:
            with urlopen(Request(url, headers={"User-Agent": "SenseCraftTraining/1.0"}), timeout=30) as resp:
                data = json.loads(resp.read().decode("utf-8"))
        except (HTTPError, URLError, OSError, ValueError):
            _die("Could not search Wikimedia Commons. Check the network and retry.")
        page_map = ((data.get("query") or {}).get("pages") or {})
        for info in page_map.values():
            if downloaded >= args.count:
                break
            sizes = (info.get("imageinfo") or [{}])[0]
            thumb = sizes.get("thumburl")
            if not thumb or (sizes.get("width") or 0) < 200 or (sizes.get("height") or 0) < 200:
                skipped_invalid += 1
                continue
            try:
                with urlopen(Request(thumb, headers={"User-Agent": "SenseCraftTraining/1.0"}), timeout=30) as resp:
                    raw = resp.read()
                with Image.open(io.BytesIO(raw)) as im:
                    im = ImageOps.exif_transpose(im).convert("RGB")
                    if min(im.size) < 100:
                        raise ValueError("too small")
                    buf = io.BytesIO()
                    im.save(buf, "JPEG", quality=88)
            except (HTTPError, URLError, OSError, ValueError):
                skipped_invalid += 1
                continue
            try:
                dataset.save_photo(root, groups, group, buf.getvalue())
            except dataset.DuplicateImage:
                skipped_duplicate += 1
                continue
            except ValueError:
                skipped_invalid += 1
                continue
            downloaded += 1
        continuation = data.get("continue") or {}
        if "gsroffset" not in continuation:
            break
        offset = int(continuation["gsroffset"])
    _print({"ok": downloaded > 0, "group": group, "query": query, "requested": args.count,
            "downloaded": downloaded, "skipped_invalid": skipped_invalid,
            "skipped_duplicate": skipped_duplicate, "source": "web",
            "next": "Images come from Wikimedia Commons; check each one in the page (rights stay with their authors)."})
    if not downloaded:
        raise SystemExit(1)


def cmd_collect_annotate(args: argparse.Namespace) -> None:
    """List detection photos (--check-only) or write boxes estimated by looking at them (--boxes).

    Boxes in --boxes JSON are fractions of the image size, e.g.
    [{"image": "abc.jpg", "rects": [{"x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4}]}].
    The user then only checks and fixes them on the collection page.
    """
    root = Path(args.dataset_dir).resolve()
    plan = dataset.read_plan(root)
    if not plan or plan["task"] != "detection":
        _die("collect-annotate needs a detection collection started with collect-serve.")
    group = args.group or plan["groups"][0]
    if group not in plan["groups"]:
        _die("Unknown group for this detection collection.")
    paths = dataset.photos(root / group)

    def status() -> List[Dict[str, Any]]:
        items, seen = [], set()
        for path in paths:
            try:
                size, digest, _ = dataset.inspect_image(path.read_bytes(), seen)
                boxes = dataset.read_boxes(path, digest, size)
                items.append({"image": path.name, "path": str(path), "size": list(size), "boxes": len(boxes)})
            except ValueError as exc:
                items.append({"image": path.name, "path": str(path), "error": str(exc)})
        return items

    if args.check_only:
        items = status()
        missing = [i["image"] for i in items if not i.get("boxes")]
        _print({"ok": True, "group": group, "total": len(items), "missing": missing, "items": items})
        return
    try:
        raw = sys.stdin.read() if args.boxes == "-" else Path(args.boxes).read_text(encoding="utf-8")
        entries = json.loads(raw)
    except (OSError, ValueError) as exc:
        _die(f"Could not read the boxes JSON: {exc}")
    if not isinstance(entries, list):
        _die("The boxes JSON must be a list of {image, rects} entries.")
    by_name = {p.name: p for p in paths}
    staged, seen_names = [], set()
    for entry in entries:
        if not isinstance(entry, dict) or not isinstance(entry.get("image"), str):
            _die("Each boxes entry needs an image file name.")
        name = entry["image"]
        if name in seen_names or name not in by_name:
            _die(f"Unknown or repeated image in the boxes JSON: {name}")
        seen_names.add(name)
        path = by_name[name]
        size, digest, _ = dataset.inspect_image(path.read_bytes())
        existed = bool(dataset.read_boxes(path, digest, size))
        staged.append((path, _pixel_boxes(entry.get("rects"), size), existed))
    total = replaced = 0
    for path, pixels, existed in staged:
        dataset.save_boxes(path, pixels)
        total += len(pixels)
        replaced += existed
    missing = [i["image"] for i in status() if not i.get("boxes")]
    _print({"ok": True, "group": group, "annotated": len(staged), "boxes": total, "replaced": replaced,
            "missing": missing,
            "next": "Ask the user to open the photos on the collection page and fix or delete wrong boxes."})


def _device_audio_chunks(device: int, port: str, stop: Event):
    """Yield 44.1 kHz float chunks from a confirmed device microphone."""
    import audio_data
    from sscma_serial import AudioSession

    with AudioSession(device, port) as session:
        while not stop.is_set():
            samples, rate = session.read()
            yield audio_data.resample(samples, rate)


def cmd_capture_device(args: argparse.Namespace) -> None:
    root = Path(args.dataset_dir).resolve()
    plan = dataset.read_plan(root)
    if not plan or plan.get("source") != "device" or args.group not in plan["groups"]:
        _die("Start a device collection with this group before sampling.")
    device = plan.get("device")
    dataset.select_group(root, args.group)
    plan = {**plan, "port": args.port}
    dataset.write_json(root / dataset.PLAN, plan)
    saved = skipped = 0
    if plan["task"] == "audio":
        import audio_data

        # Consecutive 44032-sample segments, as audioUtils.splitAudioIntoSegments.
        buffer: List[float] = []
        stop = Event()
        deadline = time.monotonic() + 30 + 3 * args.count
        for chunk in _device_audio_chunks(device, args.port, stop):
            buffer.extend(chunk)
            while len(buffer) >= audio_data.SEGMENT and saved < args.count:
                audio_data.save_sample(root, plan["groups"], args.group,
                                       audio_data.to_wav(buffer[:audio_data.SEGMENT]))
                del buffer[:audio_data.SEGMENT]
                saved += 1
            if saved >= args.count or time.monotonic() > deadline:
                stop.set()
                break
    else:
        from sscma_serial import capture

        for jpeg in capture(device, args.port, args.count, args.interval):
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
    import audio_data
    import sscma_serial

    task = args.task or previous.get("task", "classification")
    source = args.source or previous.get("source", "computer")
    device = _resolve_device(args.device) if args.device else previous.get("device")
    sound = task == "audio"
    default_goal = 10 if task == "detection" else 20
    goal = args.goal if args.goal is not None else previous.get("goal", default_goal)
    if type(goal) is not int or goal < 1:
        _die("goal must be positive")
    requested = args.group or previous.get("groups", ["Photos"])
    if sound:
        # audioUtils.validateTrainingData: Background Noise first, 8-30 samples per sound.
        if device not in AUDIO_DEVICES:
            _die("Sound classification targets XIAO ESP32S3 Sense, ReSpeaker or reCamera Pro; pass --device.")
        if source == "device" and device not in sscma_serial.AUDIO_DEVICES:
            _die("Record reCamera Pro sounds with the computer microphone.")
        if not audio_data.MIN_CLASS <= goal <= audio_data.MAX_SAMPLES:
            _die(f"Sound goal must be {audio_data.MIN_CLASS}-{audio_data.MAX_SAMPLES} samples per group.")
        requested = [audio_data.NOISE_NAME] + [g for g in requested if g != audio_data.NOISE_NAME]
        audio_data.validate_plan_groups(requested)
    elif source == "device" and device not in sscma_serial.CAMERA_DEVICES:
        _die("Device photos need a Watcher, Grove Vision AI V2, A1102 or XIAO ESP32S3 Sense camera.")
    groups = dataset.validate_groups(root, requested)
    if task == "detection" and len(groups) != 1:
        _die("Use one object group for detection.")
    lang = args.lang or previous.get("lang")
    if lang not in HTML_LANG:
        lang = "en"
    plan = {"task": task, "source": source, "groups": groups, "goal": goal, "device": device, "lang": lang}
    if args.device_port or previous.get("port"):
        plan["port"] = args.device_port or previous.get("port")
    watcher = task == "classification" and device in BROWSER_CLASSIFY_DEVICES
    live = {"jpeg": b"", "seq": 0, "recording": False, "saved": 0, "skipped": 0, "cue": "", "error": "",
            "firmware": None, "window": [0.0] * audio_data.SEGMENT, "level": 0.0}
    sound_cache: Dict[str, Any] = {"key": None, "trained": None}
    stop_live = Event()
    captured: Dict[str, Path] = {}
    lock = Lock()

    def trained_model():
        path = root / browser_training.MODEL_FILE
        if not path.is_file():
            return None
        return json.loads(path.read_text(encoding="utf-8"))

    def sound_model():
        """The trained sound model, or None when missing or stale for the current samples."""
        path = root / audio_data.MODEL_FILE
        if not path.is_file():
            return None
        found = {g: audio_data.samples(root / g) for g in groups}
        key = (path.stat().st_mtime_ns, tuple((p.name, p.stat().st_mtime_ns) for g in groups for p in found[g]))
        if sound_cache["key"] != key:
            model = json.loads(path.read_text(encoding="utf-8"))
            try:
                weights = audio_data.validate_model(model, root)[3]
            except ValueError:
                model = weights = None
            sound_cache.update(key=key, trained=(model, weights) if model else None)
        return sound_cache["trained"]

    def sound_url(path: Path) -> str:
        return "/sound/" + quote(f"{path.parent.name}/{path.name}")

    def add_group(name: str) -> None:
        if task != "classification":
            raise ValueError("Groups are fixed for this collection.")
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

        def sound_get(self, route: str) -> None:
            if route == "/collection":
                with lock:
                    current = dataset.read_plan(root) or plan
                    if current.get("port"):
                        plan["port"] = current["port"]
                    items = [{"name": g, "noise": g == audio_data.NOISE_NAME, "goal": audio_data.goal_for(g, goal),
                              "samples": [{"url": sound_url(p)} for p in audio_data.samples(root / g)]}
                             for g in groups]
                    selection = json.loads((root / dataset.SELECTION).read_text(encoding="utf-8"))
                    record_path = root / dataset.RECORD
                    record = json.loads(record_path.read_text(encoding="utf-8")) if record_path.is_file() else {}
                    trained = sound_model()
                    data = {
                        **plan, "groups": items, "selection": selection,
                        "recording": {"on": bool(record.get("on")) and record.get("group") in groups,
                                      "group": record.get("group") if record.get("group") in groups else None},
                        "trained": bool(trained),
                        "validation": trained[0].get("validation") if trained else None,
                        "live": {key: live[key] for key in ("recording", "saved", "error", "firmware")},
                        "auth": _pending_auth_url(),
                    }
                return self.reply(json.dumps(data).encode(), "application/json")
            if route == "/audio-input":
                with lock:
                    payload = audio_data.training_input(root)
                return self.reply(json.dumps(payload).encode(), "application/json")
            if route.startswith("/sound/"):
                parts = route.split("/")
                if len(parts) == 4 and parts[2] in groups:
                    path = root / parts[2] / parts[3]
                    if audio_data.is_sample(path) and path.parent == root / parts[2]:
                        return self.reply(path.read_bytes(), "audio/wav")
                return self.send_error(404)
            if route in ("/preview-sound/model.json", "/preview-sound/weights.bin"):
                with lock:
                    trained = sound_model()
                if not trained:
                    raise ValueError("Train the sound classifier before live recognition.")
                model, weights = trained
                if route.endswith("weights.bin"):
                    return self.reply(weights, "application/octet-stream")
                topology = dict(model["topology"])
                topology["weightsManifest"] = [{"paths": ["./weights.bin"],
                                                "weights": topology["weightsManifest"][0]["weights"]}]
                return self.reply(json.dumps(topology).encode(), "application/json")
            if route == "/device-audio":
                import struct

                with lock:
                    if live["error"] or not live["seq"]:
                        raise ValueError(live["error"] or "Waiting for the device microphone.")
                    window, level = list(live["window"]), live["level"]
                data = struct.pack(f"<{len(window)}f", *window)
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("X-Level", f"{level:.3f}")
                self.end_headers()
                self.wfile.write(data)
                return None
            return self.send_error(404)

        def do_GET(self) -> None:
            if self.headers.get("Host") != address:
                return self.send_error(403)
            route = unquote(urlsplit(self.path).path)
            pages = (("/", "/audio.html", "/audio.js") if sound else
                     ("/", "/index.html", "/collect.js", "/watcher.js", "/preview.html", "/preview.js"))
            if route in pages + ("/collect.css", "/i18n.js", "/logo.svg"):
                asset = assets / (route[1:] or ("audio.html" if sound else "index.html"))
                data = asset.read_bytes()
                if asset.suffix == ".html":
                    # Pages read <html lang> before first paint to pick their text.
                    data = data.replace(b'<html lang="en">', f'<html lang="{HTML_LANG[lang]}">'.encode(), 1)
                return self.reply(data, mimetypes.guess_type(asset.name)[0] or "text/plain")
            try:
                if (watcher or sound) and route.startswith("/runtime/"):
                    return self.reply(*browser_training.asset(CONFIG_DIR / "browser-v1", route[len("/runtime/"):]))
                if sound:
                    return self.sound_get(route)
                if watcher and route == "/watcher-input":
                    with lock:
                        payload = browser_input(root)
                        payload["snapshot"] = browser_training.snapshot(payload)
                    return self.reply(json.dumps(payload).encode(), "application/json")
                if watcher and route in ("/preview/model.json", "/preview/weights.bin", "/preview/metadata.json"):
                    with lock:
                        model = trained_model()
                        if not model:
                            raise ValueError("Train the classifier before opening preview.")
                        payload = browser_input(root)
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
                        "live": {key: live[key] for key in ("recording", "saved", "skipped", "cue", "error", "firmware")},
                        "recording": recording,
                        "auth": _pending_auth_url(),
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
                # The sound model carries every sample spectrogram (about 40 KB each).
                limit = 64 if sound and self.path == "/audio-model" else 16
                if not 0 < length <= limit * 1024 * 1024:
                    return self.send_error(413)
                body = self.rfile.read(length)
                with lock:
                    if sound and self.path == "/audio-model":
                        audio_data.save_model(root, json.loads(body))
                    elif sound and self.path.startswith("/capture-sound/"):
                        group = unquote(self.path[len("/capture-sound/"):])
                        if group in groups and len(audio_data.samples(root / group)) >= audio_data.MAX_SAMPLES:
                            raise ValueError(f"{group} already has {audio_data.MAX_SAMPLES} samples.")
                        audio_data.save_sample(root, groups, group, body)
                    elif sound and self.path.startswith(("/capture/", "/annotations", "/remove", "/group")):
                        return self.send_error(404)
                    elif watcher and self.path == "/watcher-model":
                        browser_training.save(root, json.loads(body), browser_input(root))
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

    def read_record():
        record_path = root / dataset.RECORD
        record = json.loads(record_path.read_text(encoding="utf-8")) if record_path.is_file() else {}
        group = record.get("group")
        return record_path, group, bool(record.get("on")) and group in groups

    def sound_loop(port: str) -> None:
        # connectAudioDevice.vue: rolling window for the page, consecutive segments while recording.
        pending: List[float] = []
        for chunk in _device_audio_chunks(device, port, stop_live):
            if plan.get("port") != port:
                return
            record_path, group, recording = read_record()
            with lock:
                window = live["window"]
                window.extend(chunk)
                del window[:max(0, len(window) - audio_data.SEGMENT)]
                live["level"] = max((abs(v) for v in chunk), default=0.0)
                live["seq"] += 1
                live["error"] = ""
                live["recording"] = recording
                if not recording:
                    pending.clear()
                    continue
                pending.extend(chunk)
                while len(pending) >= audio_data.SEGMENT:
                    if len(audio_data.samples(root / group)) >= audio_data.goal_for(group, goal):
                        dataset.write_json(record_path, {"on": False, "group": group})
                        live["recording"] = False
                        pending.clear()
                        break
                    audio_data.save_sample(root, groups, group, audio_data.to_wav(pending[:audio_data.SEGMENT]))
                    del pending[:audio_data.SEGMENT]
                    live["saved"] += 1

    def live_loop() -> None:
        from sscma_serial import CameraSession, FirmwareRequired

        cue = 0
        changed = time.monotonic()
        # Leave the port alone after a firmware error until `flash-firmware --dataset-dir` stamps the plan.
        blocked = None
        while not stop_live.is_set():
            disk = dataset.read_plan(root) or {}
            if disk.get("port"):
                plan["port"] = disk["port"]
            port = plan.get("port")
            if source != "device" or not isinstance(port, str) or not port:
                stop_live.wait(0.5)
                continue
            if blocked == (port, disk.get("firmware_flashed")):
                stop_live.wait(0.5)
                continue
            if blocked:
                blocked = None
                with lock:
                    live["firmware"] = None
                    live["error"] = ""
            try:
                if sound:
                    sound_loop(port)
                    continue
                with CameraSession(device, port) as session:
                    for _ in range(2):
                        session.frame()
                    while not stop_live.is_set() and plan.get("port") == port:
                        jpeg = session.frame()
                        record_path, group, recording = read_record()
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
            except FirmwareRequired as exc:
                blocked = (port, disk.get("firmware_flashed"))
                with lock:
                    live["firmware"] = {"reason": exc.reason, "task": exc.task}
                    live["error"] = str(exc)
                    live["recording"] = False
                print(json.dumps({"firmware_required": {"device": DEVICE_NAMES.get(device), "port": port,
                                                        "reason": exc.reason, "task": exc.task},
                                  "next": "Run flash-firmware with --dataset-dir for this collection."}),
                      file=sys.stderr, flush=True)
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
    rec.add_argument("--framework", default="1,3,5,7,11")
    rec.add_argument("--device", default="36,41,37,32,40,52,53")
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

    convert = sub.add_parser("convert-browser",
                             help="Validate or upload a browser-trained image or sound classifier for conversion")
    convert.add_argument("--dir", required=True)
    mode = convert.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check-only", action="store_true")
    mode.add_argument("--confirm-upload", action="store_true", help="Send the model and labeled samples to SenseCraft")
    convert.add_argument("--wait", action="store_true")
    convert.add_argument("--timeout", type=int, default=1800)
    convert.add_argument("--interval", type=float, default=5.0)
    convert.set_defaults(func=cmd_convert_browser)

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

    deploy = sub.add_parser("deploy", help="Deploy a model to a device; without a confirm flag only print the plan")
    deploy.add_argument("--device", required=True)
    deploy.add_argument("--saved-id", help="saved_model_id returned by save")
    deploy.add_argument("--model-id", help="reCamera only: finished training job id")
    deploy.add_argument("--name", help="reCamera only: model name shown in the workspace")
    deploy.add_argument("--port", help="Confirmed serial port (Watcher, Grove, A1102, XIAO, ReSpeaker)")
    deploy.add_argument("--ip", help=f"reCamera (default {RECAMERA_USB_IP}) or reCamera Pro address")
    deploy.add_argument("--confirm-flash", action="store_true", help="Serial devices: flash after the user agrees")
    deploy.add_argument("--allow-firmware-update", action="store_true",
                        help="Serial devices: also write the firmware update shown in the plan")
    deploy.add_argument("--confirm-open", action="store_true", help="reCamera: open the device workspace")
    deploy.add_argument("--confirm-deploy", action="store_true", help="reCamera Pro: open the local deploy page")
    deploy.add_argument("--lang", choices=tuple(HTML_LANG), help="Deploy and device test page language")
    deploy.add_argument("--timeout", type=int, default=900, help="reCamera Pro: seconds to wait for the page")
    deploy.add_argument("--no-preview", action="store_true",
                        help="Serial devices: do not open the device test page after deploying")
    deploy.add_argument("--preview-minutes", type=float, default=20,
                        help="Serial devices: how long the device test page runs")
    deploy.set_defaults(func=cmd_deploy)

    flash = sub.add_parser("flash-firmware",
                           help="Write the SenseCraft firmware for a serial device; without --confirm-flash only plan")
    flash.add_argument("--device", required=True)
    flash.add_argument("--port", required=True, help="Confirmed serial port")
    flash.add_argument("--task", choices=("image", "audio"), default="image",
                       help="XIAO ESP32S3 Sense firmware type; ReSpeaker is always audio")
    flash.add_argument("--confirm-flash", action="store_true", help="Write after the user agrees")
    flash.add_argument("--dataset-dir", help="Collection to resume on this port after flashing")
    flash.set_defaults(func=cmd_flash_firmware)

    test = sub.add_parser("device-preview", help="Open the live on-device results page for a deployed model")
    test.add_argument("--device", required=True)
    test.add_argument("--port", required=True, help="Confirmed serial port")
    test.add_argument("--task", choices=("image", "audio"), default="image",
                      help="Model type on XIAO ESP32S3 Sense; ReSpeaker is always audio")
    test.add_argument("--minutes", type=float, default=20)
    test.add_argument("--lang", choices=tuple(HTML_LANG), help="Page language; match the user's language")
    test.set_defaults(func=cmd_device_preview)

    serve = sub.add_parser("collect-serve", help="Preview and collect images or sounds in a local dataset")
    serve.add_argument("--host", choices=("127.0.0.1", "localhost"), default="127.0.0.1")
    serve.add_argument("--port", type=int, default=8765)
    serve.add_argument("--dataset-dir", help="Private dataset root; defaults to a new temporary directory")
    serve.add_argument("--group", action="append", help="Planned group folder; repeat for each group")
    serve.add_argument("--goal", type=int, help="Planned photos or sound samples per group")
    serve.add_argument("--source", choices=("computer", "device", "files"))
    serve.add_argument("--task", choices=("classification", "detection", "audio"))
    serve.add_argument("--device", help="Deployment target, independent of the camera or microphone source")
    serve.add_argument("--device-port", help="Confirmed device serial port for the live picture or sound")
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
    capture = sub.add_parser("capture-device", help="Capture photos or 1-second sounds from a confirmed device port")
    capture.add_argument("--port", required=True)
    capture.add_argument("--confirm-device", action="store_true", required=True)
    capture.add_argument("--count", type=int, default=1)
    capture.add_argument("--interval", type=float, default=1.0)
    capture.set_defaults(func=cmd_capture_device)
    for command in (select, capture):
        command.add_argument("--dataset-dir", required=True)
        command.add_argument("--group", required=True)

    annotate = sub.add_parser(
        "collect-annotate",
        help="Detection: list photos needing boxes, or write boxes estimated from the photos (fractions 0-1)")
    annotate.add_argument("--dataset-dir", required=True)
    annotate.add_argument("--group", help="Object group; defaults to the collection's only group")
    annotate_mode = annotate.add_mutually_exclusive_group(required=True)
    annotate_mode.add_argument("--check-only", action="store_true",
                               help="List photos, sizes and current box counts; writes nothing")
    annotate_mode.add_argument("--boxes", metavar="FILE",
                               help="JSON [{image, rects:[{x,y,width,height} fractions]}]; - reads stdin")
    annotate.set_defaults(func=cmd_collect_annotate)

    synth = sub.add_parser(
        "collect-synth",
        help="Generate synthetic images (detection gets boxes) or sounds into an existing collection group")
    synth.add_argument("--dataset-dir", required=True)
    synth.add_argument("--group", required=True)
    synth.add_argument("--count", type=int, default=10)
    synth.add_argument("--kind", choices=("shape", "text"), default="shape",
                       help="Images only: drawn shapes or the group name rendered as text")
    synth.add_argument("--seed", type=int, default=0, help="Reproducible generation seed")
    synth.set_defaults(func=cmd_collect_synth)

    web = sub.add_parser(
        "collect-web",
        help="Download images or sounds from Wikimedia Commons into an existing collection group")
    web.add_argument("--dataset-dir", required=True)
    web.add_argument("--group", required=True)
    web.add_argument("--query", help="Search words; defaults to the group name")
    web.add_argument("--count", type=int, default=20)
    web.set_defaults(func=cmd_collect_web)

    return p


def main(argv: Optional[List[str]] = None) -> None:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        args.func(args)
    except ValueError as exc:
        reason = getattr(exc, "reason", None)
        if reason in ("missing", "type"):  # sscma_serial.FirmwareRequired
            _print({"ok": False, "error": str(exc), "firmware_required": {
                "device": DEVICE_NAMES.get(exc.device), "reason": reason, "task": exc.task},
                "next": f"Run flash-firmware --device {exc.device} --task {exc.task} with the confirmed port."})
            raise SystemExit(1)
        _die(str(exc))
    except OSError as exc:
        _die(str(exc))


if __name__ == "__main__":
    main()

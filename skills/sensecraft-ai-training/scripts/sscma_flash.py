"""Flash a SenseCraft library model to a user-confirmed SSCMA device port."""

import base64
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import sscma_serial as sscma
from sscma_serial import DeviceError, command, firmware_type, open_link, wait_ready
from sscma_serial import device_info as _device_info

# website-sensecraft-console@6a414c4: src/device/watcher.js, grove.js, a1102.js
# (model partition, offset packet, bootloader entry, end-of-transfer prompt) and
# src/views/sscma/grove/deploy.vue, watcher/deploy.vue (AT sequence after flashing).
_PROMPT = b"Xmodem download and burn FW image"
_END_PROMPT = b"Do you want to end file transmission and reboot system"
HIMAX = {
    37: {"address": 0xA00000, "prompt": 25.0, "end": 30.0, "settle": 1.2, "pulse": 0.05, "double": True},
    36: {"address": 0x400000, "prompt": 12.0, "end": 30.0, "settle": 0.0, "pulse": 0.1, "double": False},
    41: {"address": 0x400000, "prompt": 25.0, "end": 30.0, "settle": 1.2, "pulse": 0.05, "double": True},
}
# src/device/xiao32SscmaApp.js XIAO_S3_FLASH_*: vision model 0x400000, audio model 0x500000,
# firmware at 0 (0x10000 when its URL names an application image).
ESP_VISION_MODEL, ESP_AUDIO_MODEL, ESP_APP_OFFSET = 0x400000, 0x500000, 0x10000
ESPTOOL_VERSION = "4.8.1"
# src/device/workspaceFirmwareFetch.js WORKSPACE_DEVICE_SKU_MAP and getFirmwares (envApi.js).
FIRMWARE_API = "https://sensecap.seeed.cc/directapi/hardware/get_new_version"
FIRMWARE_SKU = {36: "sscma_grove_vision_ai_v2", 32: "sscma_xiao_ai_s3", 52: "sscma_respeaker",
                37: "sscma_watcher_grove", 41: "A1102_himax"}
# Watcher and A1102 model deploys never bundle firmware (watcher.vue passes none; grove/deploy.vue
# skips 41), so their firmware is written only when the device has no SenseCraft firmware.
DEPLOY_SKIPS_FIRMWARE = (37, 41)
XIAO_AUDIO_SKU = "xiao_audio"

# src/views/sscma/grove/xmodem.js: 128-byte blocks, CRC mode after 'C'.
_SOH, _EOT, _ACK, _NAK, _CAN, _CRC = 0x01, 0x04, 0x06, 0x15, 0x18, 0x43
_BLOCK = 128
_FILLER = 0x1A
# src/views/sscma/index.js XMODEM_DEFAULT_OPTIONS.
_MAX_TIMEOUTS, _MAX_ERRORS, _CRC_RETRIES = 30, 50, 10


def _crc16(data: bytes) -> int:
    """CRC-16/XMODEM (poly 0x1021, init 0), as crc.crc16xmodem."""
    crc = 0
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else crc << 1
            crc &= 0xFFFF
    return crc


def _offset_packet(offset: int) -> bytes:
    """Bootloader config block that moves the next image to `offset`."""
    config = bytearray(b"\xff" * 128)
    config[0:2] = b"\xc0\x5a"
    config[2:6] = offset.to_bytes(4, "little")
    config[6:10] = b"\x00\x00\x00\x00"
    config[10:12] = b"\x5a\xc0"
    return bytes(config)


def _read_byte(link, timeout: float):
    link.timeout = timeout
    value = link.read(1)
    return value[0] if value else None


def _read_until(link, marker: bytes, timeout: float, keepalive: bytes = b"") -> bool:
    """Wait for `marker`; optionally keep writing `keepalive` every 10 ms."""
    link.timeout = 0.01
    deadline = time.monotonic() + timeout
    seen = bytearray()
    while time.monotonic() < deadline:
        if keepalive:
            link.write(keepalive)
        seen += link.read(max(1, link.in_waiting))
        if marker in seen:
            return True
        del seen[: max(0, len(seen) - len(marker) - 4096)]
    return False


def _xmodem_send(link, data: bytes, progress=None) -> bytes:
    """Send `data`; return the bytes read after EOT (they may already hold the end prompt)."""
    read_timeout = 20.0 if len(data) > 1024 * 1024 else 15.0
    # Prompt text (e.g. reprinted after answering "n") may precede 'C'; only silence counts as a
    # timeout, so how fast the host clears its input buffer cannot decide the outcome.
    timeouts = stray = 0
    while True:
        code = _read_byte(link, read_timeout)
        if code == _CRC:
            break
        if code is not None:
            stray += 1
            if stray > 64 * 1024:
                raise DeviceError("Bootloader did not start Xmodem.")
            continue
        timeouts += 1
        if timeouts > _MAX_TIMEOUTS:
            raise DeviceError("Bootloader did not start Xmodem.")
        time.sleep(0.5)

    total = (len(data) + _BLOCK - 1) // _BLOCK
    block, offset = 1, 0
    errors = timeouts = crc_retries = block_retries = 0
    while offset < len(data):
        payload = data[offset: offset + _BLOCK].ljust(_BLOCK, bytes([_FILLER]))
        crc = _crc16(payload)
        number = block & 0xFF
        link.write(bytes([_SOH, number, 0xFF - number]) + payload + bytes([crc >> 8, crc & 0xFF]))
        code = _read_byte(link, read_timeout)
        if code == _ACK:
            if progress:
                progress(block, total)
            block += 1
            offset += _BLOCK
            errors = timeouts = crc_retries = block_retries = 0
        elif code == _NAK:
            errors += 1
            block_retries = timeouts = 0
            if errors > _MAX_ERRORS:
                raise DeviceError("Too many Xmodem errors.")
        elif code == _CAN:
            raise DeviceError("The device canceled the transfer.")
        elif crc_retries < _CRC_RETRIES:
            crc_retries += 1
            time.sleep(0.2 + crc_retries * 0.05)
        else:
            block_retries += 1
            timeouts += 1
            if timeouts > _MAX_TIMEOUTS:
                raise DeviceError(f"Xmodem timed out at block {block}/{total}.")
            time.sleep(min(2.0, 0.2 + block_retries * 0.1 + (0.3 if len(data) > 1024 * 1024 else 0)))

    # Bootloaders differ in what follows EOT: ACK then the end prompt, the prompt then ACK, or
    # only the prompt (it then waits for y/n and never ACKs). Keep every byte so the prompt is
    # not swallowed, and treat a seen prompt as the end of transfer in any order.
    errors = timeouts = 0
    seen = bytearray()
    while True:
        link.write(bytes([_EOT]))
        deadline = time.monotonic() + read_timeout
        got_ack = got_nak = False
        while time.monotonic() < deadline:
            chunk = _read_chunk(link, min(0.2, max(0.05, deadline - time.monotonic())))
            if not chunk:
                continue
            start = len(seen)
            seen += chunk
            if _END_PROMPT in seen:
                return bytes(seen)
            if _ACK in seen[start:]:
                got_ack = True
            elif _NAK in seen[start:] and not got_ack:
                got_nak = True
                break
            if got_ack:
                # Give the prompt a moment to follow the ACK; _end_prompt keeps waiting.
                break
        if got_ack:
            return bytes(seen)
        if got_nak:
            errors += 1
            if errors > _MAX_ERRORS:
                raise DeviceError("Too many Xmodem errors.")
            continue
        timeouts += 1
        if timeouts > _MAX_TIMEOUTS:
            tail = f" Last bytes: {bytes(seen[-16:]).hex(' ')}." if seen else ""
            raise DeviceError(f"The device did not acknowledge end of transfer.{tail}")
        time.sleep(0.5)


def _read_chunk(link, timeout: float) -> bytes:
    link.timeout = timeout
    return link.read(max(1, link.in_waiting))


def _reset(link) -> None:
    # watcherHardwareReset / groveHardwareReset: RTS low, 100 ms, RTS high.
    link.rts = False
    time.sleep(0.1)
    link.rts = True


def _enter_bootloader(link, cfg) -> None:
    # watcher/a1102: clear, 50 ms, RTS pulse, "11", then '1' every 10 ms.
    # grove deploy.vue: clear, 100 ms pulses, clear, then '1' every 10 ms.
    link.reset_input_buffer()
    time.sleep(cfg["pulse"])
    link.rts = False
    time.sleep(cfg["pulse"])
    link.rts = True
    if cfg["double"]:
        link.write(b"11")
    else:
        link.reset_input_buffer()
        time.sleep(0.1)
    if not _read_until(link, _PROMPT, cfg["prompt"], keepalive=b"1"):
        raise DeviceError("The device bootloader did not respond.")
    link.write(b"1")
    time.sleep(0.1)
    link.reset_input_buffer()


def _end_prompt(link, answer: bytes, timeout: float, seen: bytes = b"") -> None:
    """Answer the end prompt, which may already have arrived together with the EOT reply."""
    if _END_PROMPT not in seen and not _read_until(link, _END_PROMPT, timeout):
        raise DeviceError("The device bootloader did not finish the transfer.")
    link.write(answer)


def flash_partition(link, data: bytes, offset: int, progress=None, cfg=None) -> None:
    """One bootloader session: optional offset block, then the image."""
    cfg = cfg or HIMAX[37]
    time.sleep(cfg["settle"])
    link.reset_input_buffer()
    time.sleep(0.2)
    _enter_bootloader(link, cfg)
    if offset:
        link.reset_input_buffer()
        seen = _xmodem_send(link, _offset_packet(offset))
        _end_prompt(link, b"n", cfg["end"], seen)
    # Do not clear input here: after "n" the bootloader may already have sent 'C' for the image.
    seen = _xmodem_send(link, data, progress)
    _end_prompt(link, b"y", cfg["end"], seen)
    time.sleep(2.0)
    link.reset_input_buffer()
    time.sleep(1.0)
    link.reset_input_buffer()


def _info_payload(info: dict) -> str:
    return base64.b64encode(json.dumps(info, ensure_ascii=False, separators=(",", ":")).encode("utf-8")).decode("ascii")


def latest_firmware(device: int, task) -> dict:
    """Firmware manifest the Console compares against VER?; {} when unavailable."""
    sku = XIAO_AUDIO_SKU if device == 32 and str(task) == "6" else FIRMWARE_SKU.get(device)
    if not sku:
        return {}
    try:
        with urlopen(Request(FIRMWARE_API + "?" + urlencode({"sku": sku, "version": ""})), timeout=20) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        if str(data.get("code")) != "0":
            return {}
        resource = str(data["data"]["resource_url"]).replace("http:", "https:", 1)
        with urlopen(Request(f"{resource}?timestamp={int(time.time() * 1000)}"), timeout=20) as resp:
            manifest = json.loads(resp.read().decode("utf-8"))
        manifest["file_url"] = resource.rsplit("/", 1)[0] + "/" + manifest["filename"]
        return manifest
    except (HTTPError, URLError, OSError, ValueError, KeyError, TypeError):
        return {}


def _download(url: str) -> bytes:
    try:
        with urlopen(Request(url, headers={"Accept": "*/*"}), timeout=300) as resp:
            raw = resp.read()
    except (HTTPError, URLError):
        raise DeviceError("Firmware download failed. Check the network and retry.") from None
    if not raw:
        raise DeviceError("Downloaded firmware is empty.")
    return raw


def inspect(device: int, port: str, task, for_deploy: bool = True) -> dict:
    """Read the device firmware without writing, and decide which SenseCraft firmware to write.

    `task` 6 is sound. For a deploy, Watcher and A1102 only get firmware when none answers;
    `flash-firmware` (for_deploy=False) also updates them when the version differs.
    """
    if device not in sscma.PROFILES:
        raise DeviceError("This device has no supported serial path.")
    spec = sscma.PROFILES[device]
    link = open_link(device, port)
    try:
        version = sscma.probe_version(link, spec.cr_frames)
        # deploy.vue getFile: the Console skips a deploy when INFO already names this model and version.
        audio = device == 52 or (device == 32 and firmware_type(version) == sscma.FW_AUDIO)
        stored = (_device_info(link, spec.cr_frames, audio) if version is not None else None) or {}
    finally:
        link.close()
    sscma_ok = version is not None
    version = version or {}
    current = str(version.get("software") or (version.get("device") or {}).get("swVer") or "")
    plan = {"device": spec.name, "sensecraft_firmware": sscma_ok, "firmware": current or None,
            "firmware_update": None,
            "running_model": {"model_id": stored.get("model_id"), "version": stored.get("version"),
                              "name": stored.get("model_name")} if stored.get("model_id") else None}
    if sscma_ok and for_deploy and device in DEPLOY_SKIPS_FIRMWARE:
        return plan
    target = sscma.FW_AUDIO if device == 52 or str(task) == "6" else sscma.FW_VISION
    running = firmware_type(version) if device == 32 and sscma_ok else target
    manifest = latest_firmware(device, task)
    if manifest and (not sscma_ok or target != running or not current or current != str(manifest.get("fwv"))):
        reason = ("not SenseCraft firmware" if not sscma_ok else
                  "firmware type" if target != running else "version")
        plan["firmware_update"] = {"to": manifest.get("fwv"), "file_url": manifest["file_url"], "reason": reason}
    elif not manifest:
        plan["firmware_check"] = "unavailable"
        if not sscma_ok or target != running:
            raise DeviceError("The device needs SenseCraft firmware, but it could not be fetched from "
                              "SenseCraft. Check the network and retry.")
    return plan


def _deploy_himax(device, port, model, info, plan, progress):
    cfg, spec = HIMAX[device], sscma.PROFILES[device]
    cr = spec.cr_frames
    payload = _info_payload(info)
    link = open_link(device, port)
    stored = reply = None
    try:
        if plan.get("firmware_update"):
            flash_partition(link, _download(plan["firmware_update"]["file_url"]), 0, progress, cfg)
            link.timeout = 0.05
            wait_ready(link, 5.0, cr)
        if device == 41:
            # grove/deploy.vue getFile: A1102 selects model slot 1 before flashing.
            command(link, "AT+MODEL=1\r", "MODEL", 2.0, cr)
            time.sleep(1.0)
        flash_partition(link, model, cfg["address"], progress, cfg)
        if device != 37:
            time.sleep(2.0)
        _reset(link)
        link.timeout = 0.05
        if device == 37:
            wait_ready(link)
            command(link, "AT+MODEL=4\r", "MODEL", 2.0)
            time.sleep(1.0)
        else:
            time.sleep(0.5)
            wait_ready(link, 2.0, cr)
        command(link, 'AT+INFO=""\r', "INFO", 2.0, cr)
        for _ in range(5):
            command(link, "AT+STAT?\r", "STAT?", 2.0, cr)
            reply = command(link, f'AT+INFO="{payload}"\r', "INFO", cr_start=cr)
            if device != 37:
                command(link, 'AT+ACTION=""\r', "ACTION", 2.0, cr)
            time.sleep(3.0)
            stored = _device_info(link, cr)
            if reply and reply.get("code") == 0 and (
                    (stored and str(stored.get("model_id")) == str(info.get("model_id")))
                    or (device != 37 and stored is None)):
                break
            reply = stored = None
    finally:
        link.close()
    if not reply:
        raise DeviceError("Model flashed, but the device did not keep its model info.")
    return stored or info


def _esptool():
    try:
        import esptool
    except ImportError:
        raise ValueError(f"Flashing this device requires esptool=={ESPTOOL_VERSION}.") from None
    if getattr(esptool, "__version__", None) != ESPTOOL_VERSION:
        raise ValueError(f"Flashing this device requires esptool=={ESPTOOL_VERSION}.")


def _esp_write(device, port, firmware_url, model, model_offset, progress):
    """esptool write_flash of the optional firmware and model; no erase."""
    _esptool()
    spec = sscma.PROFILES[device]
    # xiao/deploy.vue prepareForBootloader: quiet the AT app before esptool connects. A board in
    # download mode (BOOT held) or running other firmware may not match the USB filter; esptool still connects.
    try:
        link = open_link(device, port, ready_wait=0.5)
    except DeviceError:
        link = None
    if link is not None:
        try:
            command(link, "AT+BREAK\r", "BREAK", 2.0)
            time.sleep(2.0)
        finally:
            link.close()
        time.sleep(1.0)
    segments = []
    with tempfile.TemporaryDirectory(prefix="sensecraft-flash-") as tmp:
        if firmware_url:
            firmware = Path(tmp, "firmware.bin")
            firmware.write_bytes(_download(firmware_url))
            segments += [hex(ESP_APP_OFFSET if "application" in firmware_url.lower() else 0), str(firmware)]
        if model is not None:
            model_path = Path(tmp, "model.bin")
            model_path.write_bytes(model)
            segments += [hex(model_offset), str(model_path)]
        # deploy.vue writeFlash: keep flash size/mode/freq, no erase, compressed, 115200.
        cmd = [sys.executable, "-m", "esptool", "--chip", "esp32s3", "--port", port, "--baud", str(spec.baud),
               "--before", "default_reset", "--after", "hard_reset", "write_flash",
               "--flash_mode", "keep", "--flash_freq", "keep", "--flash_size", "keep", "-z", *segments]
        if progress:
            progress(0, 1)
        done = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                              env={**os.environ, "PYTHONUNBUFFERED": "1"})
        if done.returncode != 0:
            raise DeviceError("esptool could not write the device. Hold BOOT while replugging USB, then retry.")
        if progress:
            progress(1, 1)


def _deploy_esp(device, port, model, info, plan, task, progress):
    audio = device == 52 or str(task) == "6"
    update = plan.get("firmware_update") or {}
    _esp_write(device, port, update.get("file_url"), model,
               ESP_AUDIO_MODEL if audio else ESP_VISION_MODEL, progress)
    # deploy.vue after flash: reconnect, wait 8 s, then INFO + TRIGGER up to 5 times.
    time.sleep(2.0)
    link = open_link(device, port)
    reply = None
    try:
        time.sleep(8.0)
        payload = _info_payload(info)
        for _ in range(5):
            reply = command(link, f'AT+INFO="{payload}"\r', "INFO", 5.0)
            link.write(b'AT+TRIGGER=""\r')
            if reply and reply.get("code") == 0:
                break
            reply = None
            time.sleep(1.0)
    finally:
        link.close()
    if not reply:
        raise DeviceError("Model flashed, but the device did not keep its model info.")
    return info


def deploy_model(device: int, port: str, model: bytes, info: dict, plan: dict, progress=None) -> dict:
    """Flash firmware when `plan` says so, then the model partition, then write the model INFO."""
    if not model:
        raise ValueError("Model file is empty.")
    try:
        if device in HIMAX:
            stored = _deploy_himax(device, port, model, info, plan, progress)
        elif device in (32, 52):
            stored = _deploy_esp(device, port, model, info, plan, info.get("task"), progress)
        else:
            raise DeviceError("This device has no supported serial deploy path.")
    except (DeviceError, ValueError):
        raise
    except Exception:  # Serial backends also raise platform-specific errors.
        raise OSError("Device serial communication failed. Replug USB and retry.") from None
    return {"firmware_updated": bool(plan.get("firmware_update")), "model_id": stored.get("model_id"),
            "model_name": stored.get("model_name") or stored.get("name"), "classes": stored.get("classes")}


def flash_firmware(device: int, port: str, plan: dict, task, progress=None) -> dict:
    """Write the SenseCraft firmware named by `plan` (inspect with for_deploy=False), then confirm VER?."""
    update = plan.get("firmware_update")
    if not update:
        raise DeviceError("The firmware plan has nothing to write.")
    try:
        if device in HIMAX:
            link = open_link(device, port, ready_wait=0.5)
            try:
                flash_partition(link, _download(update["file_url"]), 0, progress, HIMAX[device])
                _reset(link)
            finally:
                link.close()
        elif device in (32, 52):
            _esp_write(device, port, update["file_url"], None, 0, progress)
        else:
            raise DeviceError("This device has no supported firmware flashing path.")
        time.sleep(2.0)
        link = open_link(device, port)
        try:
            version = sscma.probe_version(link, sscma.PROFILES[device].cr_frames, tries=3)
        finally:
            link.close()
    except (DeviceError, ValueError):
        raise
    except Exception:  # Serial backends also raise platform-specific errors.
        raise OSError("Device serial communication failed. Replug USB and retry.") from None
    if version is None:
        raise DeviceError("Firmware was written, but the device does not answer yet. Replug USB and retry.")
    current = str(version.get("software") or (version.get("device") or {}).get("swVer") or "")
    return {"firmware": current or None, "firmware_type": firmware_type(version) if device == 32 else None}

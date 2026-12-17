"""Flash a SenseCraft model to a user-confirmed Watcher Himax serial port."""

import base64
import json
import time

from watcher_capture import _BAUD, _USB, _CaptureError, _frames, _wait_ready

# website-sensecraft-console@6a414c4: src/device/watcher.js
# (WATCHER_FLASH_MODEL_PARTITION_ADDRESS, watcherBuildFlashOffsetPacket,
# watcherEnterXmodemBootloader, watcherRespondXmodemEndTransmissionPrompt).
MODEL_ADDRESS = 0xA00000
_PROMPT = b"Xmodem download and burn FW image"
_END_PROMPT = b"Do you want to end file transmission and reboot system"
_PROMPT_TIMEOUT = 25.0
_END_TIMEOUT = 10.0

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


def _xmodem_send(link, data: bytes, progress=None) -> None:
    read_timeout = 20.0 if len(data) > 1024 * 1024 else 15.0
    timeouts = 0
    while True:
        code = _read_byte(link, read_timeout)
        if code == _CRC:
            break
        timeouts += 1
        if timeouts > _MAX_TIMEOUTS:
            raise _CaptureError("Watcher bootloader did not start Xmodem.")
        if code is None:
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
                raise _CaptureError("Too many Xmodem errors.")
        elif code == _CAN:
            raise _CaptureError("Watcher canceled the transfer.")
        elif crc_retries < _CRC_RETRIES:
            crc_retries += 1
            time.sleep(0.2 + crc_retries * 0.05)
        else:
            block_retries += 1
            timeouts += 1
            if timeouts > _MAX_TIMEOUTS:
                raise _CaptureError(f"Xmodem timed out at block {block}/{total}.")
            time.sleep(min(2.0, 0.2 + block_retries * 0.1 + (0.3 if len(data) > 1024 * 1024 else 0)))

    errors = timeouts = 0
    while True:
        link.write(bytes([_EOT]))
        code = _read_byte(link, read_timeout)
        if code == _ACK:
            return
        if code == _NAK:
            errors += 1
            if errors > _MAX_ERRORS:
                raise _CaptureError("Too many Xmodem errors.")
            continue
        timeouts += 1
        if timeouts > _MAX_TIMEOUTS:
            raise _CaptureError("Watcher did not acknowledge end of transfer.")
        if code is None:
            time.sleep(0.5)


def _reset(link) -> None:
    # watcher.js watcherHardwareReset: RTS low, 100 ms, RTS high.
    link.rts = False
    time.sleep(0.1)
    link.rts = True


def _enter_bootloader(link) -> None:
    link.reset_input_buffer()
    time.sleep(0.05)
    link.rts = False
    time.sleep(0.05)
    link.rts = True
    link.write(b"11")
    if not _read_until(link, _PROMPT, _PROMPT_TIMEOUT, keepalive=b"1"):
        raise _CaptureError("Watcher bootloader did not respond.")
    link.write(b"1")
    time.sleep(0.1)
    link.reset_input_buffer()


def _end_prompt(link, answer: bytes) -> None:
    if not _read_until(link, _END_PROMPT, _END_TIMEOUT):
        raise _CaptureError("Watcher bootloader did not finish the transfer.")
    link.write(answer)


def flash_partition(link, data: bytes, offset: int, progress=None) -> None:
    """One bootloader session: optional offset block, then the image."""
    time.sleep(1.2)
    link.reset_input_buffer()
    time.sleep(0.2)
    _enter_bootloader(link)
    if offset:
        link.reset_input_buffer()
        _xmodem_send(link, _offset_packet(offset))
        _end_prompt(link, b"n")
    link.reset_input_buffer()
    _xmodem_send(link, data, progress)
    _end_prompt(link, b"y")
    time.sleep(2.0)
    link.reset_input_buffer()
    time.sleep(1.0)
    link.reset_input_buffer()


def _command(link, line: str, name: str, timeout: float = 5.0):
    """Send one AT line and return the matching type-0 reply, if any."""
    link.reset_input_buffer()
    link.write(line.encode("utf-8"))
    link.timeout = 0.05
    for obj in _frames(link, time.monotonic() + timeout):
        if obj.get("type") == 0 and obj.get("name") == name:
            return obj
    return None


def _device_info(link):
    reply = _command(link, "AT+INFO?\r", "INFO?")
    raw = ((reply or {}).get("data") or {}).get("info")
    if not raw:
        return None
    try:
        return json.loads(base64.b64decode(raw).decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        return None


def deploy_model(port: str, model: bytes, info: dict, progress=None) -> dict:
    """Flash `model` at the model partition, then write and verify its INFO."""
    if not isinstance(port, str) or not port.strip():
        raise ValueError("Confirm the Watcher Himax serial port.")
    if not model:
        raise ValueError("Model file is empty.")
    try:
        import serial
        from serial.tools import list_ports
    except (ImportError, OSError):
        raise ValueError("Watcher flashing requires pyserial==3.5.") from None
    if getattr(serial, "__version__", None) != "3.5":
        raise ValueError("Watcher flashing requires pyserial==3.5.")
    if not any(p.device == port and (p.vid, p.pid) == _USB for p in list_ports.comports()):
        raise _CaptureError("The confirmed port does not match the Watcher USB filter.")
    # watcher/deploy.vue sendFile -> retryFn: MODEL=4, clear INFO, set INFO, at most 5 tries.
    payload = base64.b64encode(
        json.dumps(info, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    ).decode("ascii")
    try:
        link = serial.Serial(port, _BAUD, timeout=0.05, write_timeout=5)
        try:
            _wait_ready(link)
            version = (_command(link, "AT+VER?\r", "VER?") or {}).get("data")
            flash_partition(link, model, MODEL_ADDRESS, progress)
            _reset(link)
            link.timeout = 0.05
            _wait_ready(link)
            _command(link, "AT+MODEL=4\r", "MODEL", timeout=2.0)
            time.sleep(1.0)
            _command(link, 'AT+INFO=""\r', "INFO", timeout=2.0)
            stored = None
            for _ in range(5):
                _command(link, "AT+STAT?\r", "STAT?", timeout=2.0)
                reply = _command(link, f'AT+INFO="{payload}"\r', "INFO")
                time.sleep(3.0)
                stored = _device_info(link)
                if reply and reply.get("code") == 0 and stored and \
                        str(stored.get("model_id")) == str(info.get("model_id")):
                    break
                stored = None
        finally:
            link.close()
    except _CaptureError:
        raise
    except Exception:  # Serial backends also raise platform-specific errors.
        raise OSError("Watcher serial communication failed. Replug USB and retry.") from None
    if not stored:
        raise _CaptureError("Model flashed, but the Watcher did not keep its model info.")
    return {"firmware": version, "model_id": stored.get("model_id"),
            "model_name": stored.get("model_name") or stored.get("name"),
            "classes": stored.get("classes")}

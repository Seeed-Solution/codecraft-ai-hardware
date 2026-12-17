"""Single-shot JPEG capture on a user-confirmed Watcher Himax serial port."""

import base64
import json
import math
import time
from typing import Iterator

# website-sensecraft-console@6a414c4: src/device/watcher.js (USB filter, baud,
# capture timeout, watcherTrainImageSampleTriggerAt) and src/views/sscma/index.js.
_USB = (0x1A86, 0x55D2)
_BAUD = 921600
_TIMEOUT = 15.0
_SAMPLE = b"AT+SAMPLE=1\r"
# Opening the serial port resets Himax. Wait for a JSON frame or this settle.
_READY_WAIT = 3.0
# First frames after boot are often underexposed; match project capture practice.
_WARMUP = 2


class _CaptureError(ValueError):
    """Safe to display without disclosing driver or device output."""


def _frames(link, deadline):
    # src/device/serialFrameUtils.js: consumeXiaoSscmaTrainSerialChunk starts
    # at CR + '{' and balances braces outside strings, even across USB reads.
    frame = bytearray()
    depth = 0
    after_cr = quoted = escaped = False
    while time.monotonic() < deadline:
        chunk = link.read(4096)
        if not chunk:
            continue
        for byte in chunk:
            if not depth:
                start = after_cr and byte == ord("{")
                after_cr = byte == 13
                if not start:
                    continue
            frame.append(byte)
            if len(frame) > 1024 * 1024:  # src/views/sscma/grove/serial.js ring buffer
                raise _CaptureError("Watcher serial frame too large.")
            if escaped:
                escaped = False
            elif quoted and byte == ord("\\"):
                escaped = True
            elif byte == ord('"'):
                quoted = not quoted
            elif not quoted and byte == ord("{"):
                depth += 1
            elif not quoted and byte == ord("}"):
                depth -= 1
                if not depth:
                    try:
                        yield json.loads(frame)
                    except (ValueError, RecursionError):
                        pass
                    frame.clear()


def _jpeg(image: str) -> bytes:
    try:
        jpeg = base64.b64decode(image, validate=True)
    except ValueError:
        raise _CaptureError("Invalid Watcher SAMPLE encoding.") from None
    if not jpeg.startswith(b"\xff\xd8"):
        raise _CaptureError("Missing or invalid Watcher SAMPLE JPEG.")
    end = jpeg.find(b"\xff\xd9")
    if end < 0:
        raise _CaptureError("Missing or invalid Watcher SAMPLE JPEG.")
    # Himax may pad zeros after EOI; keep only a complete JPEG.
    return jpeg[: end + 2]


def _read_sample(link) -> bytes:
    # watcher.js: watcherDispatchTrainSerialFrame separates ACKs from events.
    # src/views/train/components/connectDevice.vue: sampleData -> pushPictureFn
    # receives the bare Base64 JPEG in data.image, not an INVOKE preview.
    deadline = time.monotonic() + _TIMEOUT
    for obj in _frames(link, deadline):
        if obj.get("name") != "SAMPLE":
            continue
        if type(obj.get("code")) is not int or obj["code"] != 0:
            raise _CaptureError("Watcher SAMPLE failed.")
        if type(obj.get("type")) is not int or obj["type"] != 1:
            continue
        data = obj.get("data")
        image = data.get("image") if isinstance(data, dict) else None
        if isinstance(image, str):
            return _jpeg(image)
        raise _CaptureError("Missing or invalid Watcher SAMPLE JPEG.")
    raise _CaptureError("Watcher SAMPLE timed out. Check the Himax port and firmware.")


def _wait_ready(link, ready_wait: float = _READY_WAIT) -> None:
    """Drain boot chatter until Himax speaks JSON or the settle window ends."""
    deadline = time.monotonic() + max(0.0, ready_wait)
    for _ in _frames(link, deadline):
        return


class WatcherSession:
    """One open Himax port. Reopening resets the chip, so live view keeps this."""

    def __init__(self, port: str, ready_wait: float = _READY_WAIT):
        if not isinstance(port, str) or not port.strip():
            raise ValueError("Confirm the Watcher Himax serial port.")
        self.port = port
        self.ready_wait = ready_wait
        self.link = None

    def __enter__(self):
        try:
            import serial
            from serial.tools import list_ports
        except (ImportError, OSError):
            raise ValueError("Watcher capture requires pyserial==3.5.") from None
        if getattr(serial, "__version__", None) != "3.5":
            raise ValueError("Watcher capture requires pyserial==3.5.")
        if not any(p.device == self.port and (p.vid, p.pid) == _USB for p in list_ports.comports()):
            raise _CaptureError("The confirmed port does not match the Watcher USB filter.")
        self.link = serial.Serial(self.port, _BAUD, timeout=0.05, write_timeout=1)
        _wait_ready(self.link, self.ready_wait)
        return self

    def frame(self) -> bytes:
        self.link.reset_input_buffer()
        if self.link.write(_SAMPLE) != len(_SAMPLE):
            raise OSError("Incomplete serial write.")
        return _read_sample(self.link)

    def __exit__(self, *_args):
        if self.link is not None:
            self.link.close()
            self.link = None


def capture_watcher(
    port: str,
    count: int,
    interval: float,
    *,
    warmup: int = _WARMUP,
    ready_wait: float = _READY_WAIT,
) -> Iterator[bytes]:
    """Yield JPEGs after the caller has obtained permission and confirmed the port."""
    if type(count) is not int or count < 1:
        raise ValueError("Capture count must be a positive integer.")
    if type(interval) not in (int, float) or not 0 <= interval < math.inf:
        raise ValueError("Capture interval must be finite and nonnegative.")
    if type(warmup) is not int or warmup < 0:
        raise ValueError("Warmup must be a nonnegative integer.")
    try:
        with WatcherSession(port, ready_wait) as session:
            next_write = time.monotonic()
            total = count + warmup
            kept = 0
            for index in range(total):
                time.sleep(max(0, next_write - time.monotonic()))
                next_write = time.monotonic() + max(0.5, interval)
                jpeg = session.frame()
                if index < warmup:
                    continue
                kept += 1
                yield jpeg
            if kept < count:
                raise _CaptureError("Watcher SAMPLE returned fewer frames than requested.")
    except _CaptureError:
        raise
    except Exception:  # Serial backends also raise platform-specific errors such as termios.error.
        raise OSError("Watcher serial communication failed.") from None

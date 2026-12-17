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


class _CaptureError(ValueError):
    """Safe to display without disclosing driver or device output."""


def _frames(link):
    # src/device/serialFrameUtils.js: consumeXiaoSscmaTrainSerialChunk starts
    # at CR + '{' and balances braces outside strings, even across USB reads.
    deadline = time.monotonic() + _TIMEOUT
    frame = bytearray()
    depth = 0
    after_cr = quoted = escaped = False
    while time.monotonic() < deadline:
        for byte in link.read(4096):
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


def _read_sample(link) -> bytes:
    # watcher.js: watcherDispatchTrainSerialFrame separates ACKs from events.
    # src/views/train/components/connectDevice.vue: sampleData -> pushPictureFn
    # receives the bare Base64 JPEG in data.image, not an INVOKE preview.
    for obj in _frames(link):
        if obj.get("name") != "SAMPLE":
            continue
        if type(obj.get("code")) is not int or obj["code"] != 0:
            raise _CaptureError("Watcher SAMPLE failed.")
        if type(obj.get("type")) is not int or obj["type"] != 1:
            continue
        data = obj.get("data")
        image = data.get("image") if isinstance(data, dict) else None
        if isinstance(image, str):
            try:
                jpeg = base64.b64decode(image, validate=True)
            except ValueError:
                raise _CaptureError("Invalid Watcher SAMPLE encoding.") from None
            if jpeg.startswith(b"\xff\xd8") and jpeg.endswith(b"\xff\xd9"):
                return jpeg
        raise _CaptureError("Missing or invalid Watcher SAMPLE JPEG.")
    raise _CaptureError("Watcher SAMPLE timed out. Check the Himax port and firmware.")


def capture_watcher(port: str, count: int, interval: float) -> Iterator[bytes]:
    """Yield JPEGs after the caller has obtained permission and confirmed the port."""
    if not isinstance(port, str) or not port.strip():
        raise ValueError("Confirm the Watcher Himax serial port.")
    if type(count) is not int or count < 1:
        raise ValueError("Capture count must be a positive integer.")
    if type(interval) not in (int, float) or not 0 <= interval < math.inf:
        raise ValueError("Capture interval must be finite and nonnegative.")
    try:
        import serial
        from serial.tools import list_ports
    except (ImportError, OSError):
        raise ValueError("Watcher capture requires pyserial==3.5.") from None
    if getattr(serial, "__version__", None) != "3.5":
        raise ValueError("Watcher capture requires pyserial==3.5.")

    try:
        # The USB filter cannot distinguish the two ports. Never probe either.
        if not any(p.device == port and (p.vid, p.pid) == _USB for p in list_ports.comports()):
            raise _CaptureError("The confirmed port does not match the Watcher USB filter.")
        with serial.Serial(port, _BAUD, timeout=0.05, write_timeout=1) as link:
            # No console reset, model selection or preview. Keep reading during
            # the write guard (src/device/trainAtWritePipeline.js) to avoid RX loss.
            # connectDevice.vue:startPress schedules at 500 ms, one shot at a time.
            next_write = time.monotonic() + 0.14
            for _ in range(count):
                time.sleep(max(0, next_write - time.monotonic()))
                link.reset_input_buffer()
                if link.write(_SAMPLE) != len(_SAMPLE):
                    raise OSError("Incomplete serial write.")
                next_write = time.monotonic() + max(0.5, interval)
                yield _read_sample(link)
    except _CaptureError:
        raise
    except Exception:  # Serial backends also raise platform-specific errors such as termios.error.
        raise OSError("Watcher serial communication failed.") from None

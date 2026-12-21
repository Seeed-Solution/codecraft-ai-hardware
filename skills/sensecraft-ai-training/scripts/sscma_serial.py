"""SSCMA serial sessions on a user-confirmed port: camera SAMPLE and microphone PCM."""

import base64
import json
import math
import time
from typing import Iterator, NamedTuple

# website-sensecraft-console@6a414c4: src/views/sscma/index.js DEVICE_LIST (USB filters) and
# baudRateForType; open/reset in src/device/watcher.js, grove.js, a1102.js (RTS) and
# src/views/sscma/xiao/xiaoEp32.vue, respeaker/respeakerEp32.vue (DTR).


class Profile(NamedTuple):
    name: str
    usb: tuple
    baud: int
    reset: str  # "open" (opening resets), "rts" or "dtr"
    cr_frames: bool  # frames start after CR (serialFrameUtils consumeXiao...) vs any '{'


PROFILES = {
    37: Profile("SenseCAP Watcher", ((0x1A86, 0x55D2),), 921600, "open", True),
    36: Profile("Grove Vision AI V2", ((0x1A86, 0x55D3),), 921600, "rts", False),
    41: Profile("SenseCAP A1102", ((0x1A86, 0x55D3),), 921600, "rts", False),
    32: Profile("XIAO ESP32S3 Sense", ((0x303A, 0x1001),), 115200, "dtr", True),
    52: Profile("ReSpeaker", ((0x303A, 0x1001),), 115200, "dtr", True),
}
CAMERA_DEVICES = (37, 36, 41, 32)
AUDIO_DEVICES = (32, 52)
_TIMEOUT = 15.0
_SAMPLE = b"AT+SAMPLE=1\r"
# Opening the serial port resets Himax. Wait for a JSON frame or this settle.
_READY_WAIT = 3.0
# First frames after boot are often underexposed; match project capture practice.
_WARMUP = 2
# src/device/xiao32SscmaApp.js XIAO_S3_FIRMWARE_TYPE_*.
FW_VISION, FW_VIBRATION, FW_AUDIO = 0, 1, 2


class DeviceError(ValueError):
    """Safe to display without disclosing driver or device output."""


class FirmwareRequired(DeviceError):
    """The device does not run the SenseCraft firmware this task needs; `flash-firmware` fixes it."""

    def __init__(self, device: int, reason: str, task: str = "image"):
        self.device, self.reason, self.task = device, reason, task
        what = ("does not answer as SenseCraft firmware" if reason == "missing"
                else f"runs SenseCraft firmware for another task; {task} needs the matching firmware")
        super().__init__(f"The {PROFILES[device].name} {what}. Show the flash-firmware plan and flash it "
                         "after the user agrees.")


def profile(device):
    if device not in PROFILES:
        raise DeviceError("This device has no supported serial path.")
    return PROFILES[device]


class FrameReader:
    """Incremental JSON frame parser that keeps partial frames between reads.

    src/views/sscma/serialFrameUtils.js: XIAO/Watcher frames start at CR + '{';
    Grove/A1102 balance braces from any '{'. Both ignore braces inside strings.
    """

    def __init__(self, link, cr_start=True):
        self.link, self.cr_start = link, cr_start
        self.frame = bytearray()
        self.depth = 0
        self.after_cr = self.quoted = self.escaped = False
        self.ready = []

    def _feed(self, chunk):
        for byte in chunk:
            if not self.depth:
                start = byte == ord("{") and (self.after_cr or not self.cr_start)
                self.after_cr = byte in (10, 13)
                if not start:
                    continue
            self.frame.append(byte)
            if len(self.frame) > 1024 * 1024:  # src/views/sscma/grove/serial.js ring buffer
                raise DeviceError("Device serial frame too large.")
            if self.escaped:
                self.escaped = False
            elif self.quoted and byte == ord("\\"):
                self.escaped = True
            elif byte == ord('"'):
                self.quoted = not self.quoted
            elif not self.quoted and byte == ord("{"):
                self.depth += 1
            elif not self.quoted and byte == ord("}"):
                self.depth -= 1
                if not self.depth:
                    try:
                        self.ready.append(json.loads(self.frame))
                    except (ValueError, RecursionError):
                        pass
                    self.frame.clear()
                    self.quoted = self.escaped = False

    def next(self, deadline):
        while not self.ready and time.monotonic() < deadline:
            chunk = self.link.read(4096)
            if chunk:
                self._feed(chunk)
        return self.ready.pop(0) if self.ready else None


def frames(link, deadline, cr_start=True):
    reader = FrameReader(link, cr_start)
    while True:
        obj = reader.next(deadline)
        if obj is None:
            return
        yield obj


def _jpeg(image: str) -> bytes:
    try:
        jpeg = base64.b64decode(image, validate=True)
    except ValueError:
        raise DeviceError("Invalid SAMPLE encoding.") from None
    if not jpeg.startswith(b"\xff\xd8"):
        raise DeviceError("Missing or invalid SAMPLE JPEG.")
    end = jpeg.find(b"\xff\xd9")
    if end < 0:
        raise DeviceError("Missing or invalid SAMPLE JPEG.")
    # Himax may pad zeros after EOI; keep only a complete JPEG.
    return jpeg[: end + 2]


def wait_ready(link, ready_wait: float = _READY_WAIT, cr_start=True) -> None:
    """Drain boot chatter until the device speaks JSON or the settle window ends."""
    deadline = time.monotonic() + max(0.0, ready_wait)
    for _ in frames(link, deadline, cr_start):
        return


def command(link, line: str, name: str, timeout: float = 5.0, cr_start=True):
    """Send one AT line and return the matching type-0 reply, if any."""
    link.reset_input_buffer()
    # Long lines (AT+INFO) sent in one burst at 921600 can overrun the device UART RX buffer;
    # pace them in small chunks so the result does not depend on the host or USB bridge.
    data = line.encode("utf-8")
    for start in range(0, len(data), 64):
        link.write(data[start:start + 64])
        if len(data) > 64:
            link.flush()
            time.sleep(0.002)
    link.timeout = 0.05
    for obj in frames(link, time.monotonic() + timeout, cr_start):
        if obj.get("type") == 0 and obj.get("name") == name:
            return obj
    return None


def firmware_type(version) -> int:
    """src/device/xiao32SscmaApp.js xiaoS3NormalizeFirmwareType."""
    data = version if isinstance(version, dict) else {}
    raw = data.get("fwType") or (data.get("device") or {}).get("fwType")
    s = str(raw or "").strip().lower().replace("-", "_").replace(" ", "_")
    if not s:
        return FW_VISION
    if s == "vibration" or s.endswith("_vibration"):
        return FW_VIBRATION
    audio_marks = ("sound_class", "audio_class", "sound_detect", "voice_class", "speech_class",
                   "keyword", "_kws", "microphone_class", "mic_class")
    if (s in ("sound_classification", "soundclassification", "audio_classification",
              "audioclassification", "audio") or any(m in s for m in audio_marks)
            or s.endswith("kws") or ("sscma" in s and ("sound" in s or "audio" in s))):
        return FW_AUDIO
    return FW_VISION


def open_link(device, port, ready_wait=_READY_WAIT):
    """Open a confirmed port after checking its USB identity; reset like the Console."""
    spec = profile(device)
    if not isinstance(port, str) or not port.strip():
        raise ValueError(f"Confirm the {spec.name} serial port.")
    try:
        import serial
        from serial.tools import list_ports
    except (ImportError, OSError):
        raise ValueError("Device serial access requires pyserial==3.5.") from None
    if getattr(serial, "__version__", None) != "3.5":
        raise ValueError("Device serial access requires pyserial==3.5.")
    if not any(p.device == port and (p.vid, p.pid) in spec.usb for p in list_ports.comports()):
        hint = (" If it runs other firmware, hold BOOT while plugging USB in, then retry."
                if spec.reset == "dtr" else "")
        raise DeviceError(f"The confirmed port does not match the {spec.name} USB filter.{hint}")
    link = serial.Serial(port, spec.baud, timeout=0.05, write_timeout=5)
    try:
        if spec.reset == "rts":
            # grove/a1102 connect: RTS false, 100 ms, RTS true, then 2 s.
            link.rts = False
            time.sleep(0.1)
            link.rts = True
            ready_wait = max(ready_wait, 2.0)
        elif spec.reset == "dtr":
            # xiaoEp32 connect: DTR false, 100 ms, DTR true, then 2 s.
            link.dtr = False
            time.sleep(0.1)
            link.dtr = True
            ready_wait = max(ready_wait, 2.0)
        wait_ready(link, ready_wait, spec.cr_frames)
    except Exception:
        link.close()
        raise
    return link


def probe_version(link, cr_start=True, tries: int = 2):
    """AT+VER? data, or None when the device does not speak the SenseCraft (SSCMA) protocol."""
    for _ in range(tries):
        reply = command(link, "AT+VER?\r", "VER?", 3.0, cr_start)
        if reply and reply.get("code") == 0:
            return reply.get("data") if isinstance(reply.get("data"), dict) else {}
    return None


def require_firmware(link, device: int, task: str):
    """Fail with FirmwareRequired unless the device answers with firmware for `task` (image or audio)."""
    version = probe_version(link, profile(device).cr_frames)
    if version is None:
        raise FirmwareRequired(device, "missing", task)
    if device == 32 and firmware_type(version) != (FW_AUDIO if task == "audio" else FW_VISION):
        raise FirmwareRequired(device, "type", task)
    return version


def device_info(link, cr_start=True, audio=False):
    """Model INFO the deploy stored on the device, decoded; None when absent."""
    # Sound firmware answers AT+INFO, not AT+INFO? (xiaoEp32.vue / respeakerEp32.vue infoText).
    reply = (command(link, "AT+INFO\r", "INFO", cr_start=cr_start) if audio
             else command(link, "AT+INFO?\r", "INFO?", cr_start=cr_start))
    raw = ((reply or {}).get("data") or {}).get("info")
    if not raw:
        return None
    try:
        return json.loads(base64.b64decode(raw).decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        return None


def _read_sample(link, cr_start) -> bytes:
    # src/views/train/components/connectDevice.vue: sampleData -> pushPictureFn
    # receives the bare Base64 JPEG in data.image, not an INVOKE preview.
    deadline = time.monotonic() + _TIMEOUT
    for obj in frames(link, deadline, cr_start):
        if obj.get("name") != "SAMPLE":
            continue
        if type(obj.get("code")) is not int or obj["code"] != 0:
            raise DeviceError("Device SAMPLE failed.")
        if type(obj.get("type")) is not int or obj["type"] != 1:
            continue
        data = obj.get("data")
        image = data.get("image") if isinstance(data, dict) else None
        if isinstance(image, str):
            return _jpeg(image)
        raise DeviceError("Missing or invalid SAMPLE JPEG.")
    raise DeviceError("Device SAMPLE timed out. Check the port and firmware.")


class CameraSession:
    """One open camera port. Reopening resets the device, so live view keeps this."""

    def __init__(self, device: int, port: str, ready_wait: float = _READY_WAIT):
        if device not in CAMERA_DEVICES:
            raise DeviceError("This device has no supported camera capture path.")
        self.device, self.port, self.ready_wait = device, port, ready_wait
        self.spec = profile(device)
        self.link = None

    def __enter__(self):
        self.link = open_link(self.device, self.port, self.ready_wait)
        try:
            require_firmware(self.link, self.device, "image")
            if self.device != 37:
                # Stop any running preview; SAMPLE then returns plain frames.
                command(self.link, "AT+BREAK\r", "BREAK", 1.0, self.spec.cr_frames)
        except Exception:
            self.link.close()
            self.link = None
            raise
        return self

    def frame(self) -> bytes:
        self.link.reset_input_buffer()
        if self.link.write(_SAMPLE) != len(_SAMPLE):
            raise OSError("Incomplete serial write.")
        return _read_sample(self.link, self.spec.cr_frames)

    def __exit__(self, *_args):
        if self.link is not None:
            self.link.close()
            self.link = None


def capture(device: int, port: str, count: int, interval: float, *,
            warmup: int = _WARMUP, ready_wait: float = _READY_WAIT) -> Iterator[bytes]:
    """Yield JPEGs after the caller has obtained permission and confirmed the port."""
    if type(count) is not int or count < 1:
        raise ValueError("Capture count must be a positive integer.")
    if type(interval) not in (int, float) or not 0 <= interval < math.inf:
        raise ValueError("Capture interval must be finite and nonnegative.")
    if type(warmup) is not int or warmup < 0:
        raise ValueError("Warmup must be a nonnegative integer.")
    try:
        with CameraSession(device, port, ready_wait) as session:
            next_write = time.monotonic()
            kept = 0
            for index in range(count + warmup):
                time.sleep(max(0, next_write - time.monotonic()))
                next_write = time.monotonic() + max(0.5, interval)
                jpeg = session.frame()
                if index < warmup:
                    continue
                kept += 1
                yield jpeg
            if kept < count:
                raise DeviceError("SAMPLE returned fewer frames than requested.")
    except DeviceError:
        raise
    except ValueError:
        raise
    except Exception:  # Serial backends also raise platform-specific errors such as termios.error.
        raise OSError("Device serial communication failed.") from None


# src/views/sscma/utils/adpcmRsDecode.js (IMA ADPCM, high nibble first).
_STEPS = (
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45,
    50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230,
    253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
    1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327,
    3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442,
    11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
)
_INDEX = (-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8)


def adpcm_decode(predictor: int, step_index: int, data: bytes):
    pred = max(-32768, min(32767, int(predictor)))
    index = max(0, min(88, int(step_index)))
    out = []
    for byte in data:
        for code in (byte >> 4, byte & 0x0F):
            step = _STEPS[index]
            diff = step >> 3
            if code & 4:
                diff += step
            if code & 2:
                diff += step >> 1
            if code & 1:
                diff += step >> 2
            if code & 8:
                diff = -diff
            pred = max(-32768, min(32767, pred + diff))
            index = max(0, min(88, index + _INDEX[code]))
            out.append(pred / 32768.0)
    return out


def _pcm16(raw: bytes):
    count = len(raw) // 2
    return [int.from_bytes(raw[i * 2:i * 2 + 2], "little", signed=True) / 32768.0 for i in range(count)]


class _Opus:
    decoder = None
    rate = None

    @classmethod
    def decode(cls, packet: bytes, rate: int):
        try:
            import opuslib
        except (ImportError, OSError, Exception):
            raise DeviceError("This firmware streams Opus audio. Install opuslib with libopus, "
                              "or record with the computer microphone.") from None
        if cls.decoder is None or cls.rate != rate:
            cls.decoder, cls.rate = opuslib.Decoder(rate, 1), rate
        return _pcm16(cls.decoder.decode(packet, rate // 50 * 6))


def decode_pcm_frame(data: dict):
    """One PCMData frame -> (float samples, sample rate). src/views/sscma/utils/opusDecoder.js."""
    try:
        rate = int(data.get("sr") or 0)
    except (TypeError, ValueError):
        rate = 0
    rate = rate if rate > 0 else 48000
    if data.get("ch") not in (None, 1, "1"):
        raise DeviceError("Only mono device audio is supported.")
    try:
        if isinstance(data.get("opus"), str) and data["opus"]:
            return _Opus.decode(base64.b64decode(data["opus"]), rate), rate
        if isinstance(data.get("adpcm"), str) and data["adpcm"]:
            pred = data.get("pd", data.get("predictor", 0)) or 0
            index = data.get("si", data.get("stepIndex", data.get("step_index", 0))) or 0
            return adpcm_decode(pred, index, base64.b64decode(data["adpcm"])), rate
        raw = data.get("pcm") if data.get("pcm") else data.get("data")
        if isinstance(raw, str) and raw:
            return _pcm16(base64.b64decode(raw)), rate
        if isinstance(raw, list) and raw:
            return [float(v) / 32768.0 for v in raw], rate
    except (ValueError, TypeError):
        pass
    # opusDecoder.js returns 20 ms of silence for an undecodable packet.
    return [0.0] * int(rate * 0.02), rate


class AudioSession:
    """Continuous PCM sampling: AT+START=sample ... AT+BREAK (connectAudioDevice.vue)."""

    def __init__(self, device: int, port: str):
        if device not in AUDIO_DEVICES:
            raise DeviceError("This device has no supported microphone capture path.")
        self.device, self.port = device, port
        self.link = None

    def __enter__(self):
        self.link = open_link(self.device, self.port)
        try:
            require_firmware(self.link, self.device, "audio")
            self.link.reset_input_buffer()
            self.link.write(b"AT+START=sample\r\n")
        except Exception:
            self.link.close()
            self.link = None
            raise
        self.reader = FrameReader(self.link)
        return self

    def read(self, timeout: float = 5.0):
        """Return the next decoded chunk as (samples, rate)."""
        deadline = time.monotonic() + timeout
        while True:
            obj = self.reader.next(deadline)
            if obj is None:
                break
            if obj.get("name") == "PCMData" and isinstance(obj.get("data"), dict):
                return decode_pcm_frame(obj["data"])
        raise DeviceError("No audio from the device. Check the port and the sound firmware.")

    def __exit__(self, *_args):
        if self.link is not None:
            try:
                self.link.write(b"AT+BREAK\r")
                time.sleep(0.4)
            except Exception:
                pass
            self.link.close()
            self.link = None


class PreviewSession:
    """On-device inference after deployment.

    Vision: AT+INVOKE=-1,0,0 streams INVOKE frames with image, boxes and classes
    (src/views/sscma/index.js getATConfigFn('invoke') and drawImgFn). Sound firmware:
    AT+START=sample then AT+START=invoke streams PCMData and ClassifyResult
    (src/device/xiao32SscmaApp.js audio info sequence, components/audioPreview.vue).
    """

    def __init__(self, device: int, port: str, task: str):
        profile(device)
        self.device, self.port, self.task = device, port, task
        self.cr = PROFILES[device].cr_frames
        self.link = None

    def __enter__(self):
        self.link = open_link(self.device, self.port)
        try:
            require_firmware(self.link, self.device, self.task)
            self.info = device_info(self.link, self.cr, self.task == "audio") or {}
            if self.task == "audio":
                self.link.write(b"AT+START=sample\r\n")
                time.sleep(0.5)
                self.link.write(b"AT+START=invoke\r\n")
            else:
                command(self.link, "AT+BREAK\r", "BREAK", 1.0, self.cr)
                self.link.write(b"AT+INVOKE=-1,0,0\r")
        except Exception:
            self.link.close()
            self.link = None
            raise
        self.reader = FrameReader(self.link, self.cr)
        return self

    def read(self, timeout: float = 10.0) -> dict:
        """Next result: {"image", "boxes", "classes"} for vision; {"scores", "below"} or {"level"} for sound."""
        deadline = time.monotonic() + timeout
        while True:
            obj = self.reader.next(deadline)
            if obj is None:
                break
            name, data = obj.get("name"), obj.get("data")
            if name == "INVOKE" and obj.get("type") == 0 and obj.get("code") not in (0, None):
                raise DeviceError("The device could not run the model. Deploy it again.")
            if name == "INVOKE" and obj.get("type") == 1 and isinstance(data, dict):
                image = None
                if isinstance(data.get("image"), str) and data["image"]:
                    try:
                        image = _jpeg(data["image"])
                    except DeviceError:
                        image = None
                return {"image": image, "boxes": data.get("boxes") or [], "classes": data.get("classes") or [],
                        "keypoints": data.get("keypoints") or []}
            if name == "ClassifyResult" and obj.get("type") in (2, 3) and isinstance(data, dict):
                scores = data.get("data") if isinstance(data.get("data"), list) else []
                return {"scores": scores, "below": bool(data.get("allBelowThreshold"))}
            if name == "PCMData" and isinstance(data, dict):
                samples, _ = decode_pcm_frame(data)
                return {"level": max((abs(v) for v in samples), default=0.0)}
        raise DeviceError("The device stopped sending results. Check the USB cable.")

    def __exit__(self, *_args):
        if self.link is not None:
            try:
                self.link.write(b"AT+BREAK\r")
                time.sleep(0.3)
            except Exception:
                pass
            self.link.close()
            self.link = None

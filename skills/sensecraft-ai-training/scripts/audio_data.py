"""Local sound dataset, Console convert payload and AcousticsLab package for sound classification."""

import base64
import hashlib
import io
import json
import re
import struct
import uuid
import wave
import zipfile
from datetime import datetime, timezone

import training_data as dataset

# website-sensecraft-console@6a414c4: src/views/train/audioUtils.js CONSTANTS and
# audioProcessingUtils.js (44032-sample segments at 44.1 kHz, 16-bit mono WAV).
SAMPLE_RATE = 44100
SEGMENT = 44032
FRAMES, BINS = 43, 232
NOISE_LABEL = "_background_noise_"
NOISE_NAME = "Background Noise"
MIN_NOISE, MIN_CLASS, MAX_SAMPLES, MAX_CLASSES = 20, 8, 30, 6
# src/utils/validate.js: class names are ASCII letters, digits and spaces, not digit-first.
CLASS_NAME = re.compile(r"^(?![0-9])(?=.*[a-zA-Z])[a-zA-Z0-9 ]+$")
MODEL_FILE = ".sensecraft-audio-tfjs.json"


def internal_labels(groups):
    """Noise first, then class0..; speech-commands sorts words into this same order."""
    return [NOISE_LABEL] + [f"class{i}" for i in range(len(groups) - 1)]


def validate_plan_groups(groups):
    if not groups or groups[0] != NOISE_NAME:
        raise ValueError(f'Sound classification starts with the "{NOISE_NAME}" group.')
    if len(groups) < 2 or len(groups) > MAX_CLASSES:
        raise ValueError(f"Use 1-{MAX_CLASSES - 1} sound groups besides {NOISE_NAME}.")
    for name in groups[1:]:
        if not CLASS_NAME.match(name):
            raise ValueError(f"{name}: use English letters, digits and spaces, not starting with a digit.")
    return groups


def goal_for(group, goal):
    return max(MIN_NOISE, goal) if group == NOISE_NAME else goal


def is_sample(path):
    return (not path.name.startswith(".") and path.suffix.lower() == ".wav"
            and not path.parent.is_symlink() and not path.is_symlink() and path.is_file())


def samples(folder):
    if folder.is_symlink() or not folder.is_dir():
        raise ValueError(f"Missing or invalid group: {folder.name}")
    return sorted(filter(is_sample, folder.iterdir()), key=lambda p: (p.stat().st_mtime_ns, p.name))


def to_wav(values, rate=SAMPLE_RATE) -> bytes:
    """convertFloat32ArrayToWAV: clamp, negative * 0x8000, positive * 0x7fff."""
    pcm = bytearray()
    for v in values:
        s = max(-1.0, min(1.0, float(v)))
        pcm += struct.pack("<h", int(s * 0x8000) if s < 0 else int(s * 0x7FFF))
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(bytes(pcm))
    return out.getvalue()


def read_wav(raw: bytes):
    """Return float samples of a Console-format segment (44.1 kHz mono 16-bit, 44032 samples)."""
    try:
        with wave.open(io.BytesIO(raw), "rb") as w:
            if (w.getnchannels(), w.getsampwidth(), w.getframerate()) != (1, 2, SAMPLE_RATE):
                raise ValueError("Use 44.1 kHz mono 16-bit WAV sound samples.")
            frames = w.readframes(w.getnframes())
    except (wave.Error, EOFError) as exc:
        raise ValueError("Cannot decode the sound sample.") from exc
    count = len(frames) // 2
    if count != SEGMENT:
        raise ValueError(f"Each sound sample must hold exactly {SEGMENT} samples.")
    return [v / 32768.0 for v in struct.unpack(f"<{count}h", frames)]


def resample(values, src_rate, dst_rate=SAMPLE_RATE):
    """audioProcessingUtils.resampleAudio (linear)."""
    if src_rate == dst_rate or not values:
        return list(values)
    ratio = dst_rate / src_rate
    n = int(len(values) * ratio)
    last = len(values) - 1
    out = []
    for i in range(n):
        src = i / ratio
        lo = int(src)
        hi = min(lo + 1, last)
        frac = src - lo
        out.append(values[lo] * (1 - frac) + values[hi] * frac)
    return out


def save_sample(root, groups, group, raw):
    if group not in groups or (root / group).is_symlink():
        raise ValueError("Unknown sound group.")
    read_wav(raw)
    name = uuid.uuid4().hex
    path = root / group / f"{name}.wav"
    temp = path.with_name(f".{name}.tmp")
    try:
        with temp.open("xb") as stream:
            stream.write(raw)
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)
    return path


def collection(root):
    """Ordered groups with their samples, validated for browser training."""
    plan = dataset.read_plan(root)
    if not plan or plan.get("task") != "audio":
        raise ValueError("Expected a sound classification collection.")
    groups = validate_plan_groups(plan["groups"])
    found = {g: samples(root / g) for g in groups}
    return plan, groups, found


def snapshot(groups, found):
    digest = hashlib.sha256(json.dumps(groups).encode())
    for g in groups:
        for path in found[g]:
            digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def check_counts(groups, found):
    """audioUtils.validateTrainingData: noise >= 20, other groups >= 8, at most 30 each."""
    for g in groups:
        n = len(found[g])
        need = MIN_NOISE if g == NOISE_NAME else MIN_CLASS
        if n < need:
            raise ValueError(f"{g}: need at least {need} sound samples, have {n}.")
        if n > MAX_SAMPLES:
            raise ValueError(f"{g}: use at most {MAX_SAMPLES} sound samples.")


def training_input(root):
    plan, groups, found = collection(root)
    check_counts(groups, found)
    return {
        "device": plan.get("device"),
        "classes": groups,
        "labels": internal_labels(groups),
        "samples": {g: ["/sound/" + "/".join((g, p.name)) for p in found[g]] for g in groups},
        "snapshot": snapshot(groups, found),
        "epochs": 50,
    }


def validate_model(model, root):
    plan, groups, found = collection(root)
    if not isinstance(model, dict) or model.get("snapshot") != snapshot(groups, found):
        raise ValueError("Sound samples changed. Train again before converting.")
    if model.get("labels") != internal_labels(groups):
        raise ValueError("Model labels do not match the dataset.")
    topology = model.get("topology")
    if not isinstance(topology, dict) or not topology.get("modelTopology") or not topology.get("weightsManifest"):
        raise ValueError("Missing TFJS model topology or weights manifest.")
    validation = model.get("validation")
    if not isinstance(validation, dict) or not isinstance(validation.get("accuracy"), (int, float)):
        raise ValueError("Missing browser validation results.")
    spectrograms = model.get("spectrograms")
    if not isinstance(spectrograms, dict) or any(
            not isinstance(spectrograms.get(g), list) or len(spectrograms[g]) != len(found[g]) for g in groups):
        raise ValueError("Missing sample spectrograms. Train again.")
    weights = model.get("weights")
    if not isinstance(weights, str) or not weights:
        raise ValueError("Missing trained weights.")
    return plan, groups, found, base64.b64decode(weights, validate=True)


def save_model(root, model):
    validate_model(model, root)
    dataset.write_json(root / MODEL_FILE, model)


def _frames(encoded):
    raw = base64.b64decode(encoded, validate=True)
    if len(raw) != FRAMES * BINS * 4:
        raise ValueError("Unexpected spectrogram size.")
    values = struct.unpack(f"<{FRAMES * BINS}f", raw)
    return [list(values[i * BINS:(i + 1) * BINS]) for i in range(FRAMES)]


def convert_payload(user_id, groups, found, model):
    """audioClassification.vue saveModel: data JSON plus the flat WAV ZIP for convert_by_json."""
    labels = internal_labels(groups)
    audios = {}
    archive = io.BytesIO()
    index = 1
    with zipfile.ZipFile(archive, "w") as bundle:
        for label, group in zip(labels, groups):
            items = []
            for i, (path, spec) in enumerate(zip(found[group], model["spectrograms"][group])):
                raw = path.read_bytes()
                frames = _frames(spec)
                duration = len(frames) * (256 / SAMPLE_RATE)
                items.append({
                    "frequencyFrames": frames, "blob": None, "startTime": 0,
                    "endTime": duration, "recordingDuration": duration,
                    "blobFilePath": f"sample-{i + 1}.wav", "audioData": read_wav(raw),
                })
                bundle.writestr(f"sample-{index}.wav", raw)
                index += 1
            audios[label] = items
    data = {
        "userId": user_id,
        "audios": audios,
        "metadata": {
            "words": list(groups), "type": "audio", "sampleRate": SAMPLE_RATE, "frameSize": BINS,
            "pretrainedClasses": model.get("pretrainedClasses") or [],
            "transferLearning": {"customWords": list(groups)},
        },
        "classes": list(groups),
        "manifest": {"type": "audio", "modelType": "speechCommands", "architecture": "speechCommands",
                     "appdata": {"trainEpochs": model.get("epochs", 50)}},
    }
    return data, archive.getvalue()


def tfjs_metadata(groups, tfjs_version):
    """audioModelExport.buildTfjsMetadata (reCamera Pro upload_model third file)."""
    return {"wordLabels": list(groups), "words": list(groups), "tensorflowVersion": tfjs_version,
            "packageName": "@tensorflow-models/speech-commands", "packageVersion": "0.5.4",
            "timeStamp": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
            "sampleRate": SAMPLE_RATE, "type": "audio"}


# src/vendor/alpkg (AcousticsLab package): mpk.js, msgpack.js, alpkg.js, tfjs.js.
FEATURE_DIM = 2000
_RECORDER = ("burn_core::record::memory::NamedMpkBytesRecorder"
             "<burn_core::record::settings::FullPrecisionSettings>")


class _Pack:
    def __init__(self):
        self.out = bytearray()

    def head(self, n, small, b16, b32):
        if n < 16:
            self.out.append(small | n)
        elif n <= 0xFFFF:
            self.out += bytes([b16]) + n.to_bytes(2, "big")
        else:
            self.out += bytes([b32]) + n.to_bytes(4, "big")

    def map(self, n):
        self.head(n, 0x80, 0xDE, 0xDF)

    def array(self, n):
        self.head(n, 0x90, 0xDC, 0xDD)

    def uint(self, n):
        if n < 0x80:
            self.out.append(n)
        elif n <= 0xFF:
            self.out += bytes([0xCC, n])
        elif n <= 0xFFFF:
            self.out += b"\xcd" + n.to_bytes(2, "big")
        else:
            self.out += b"\xce" + n.to_bytes(4, "big")

    def str(self, s):
        b = s.encode("utf-8")
        n = len(b)
        if n < 32:
            self.out.append(0xA0 | n)
        elif n <= 0xFF:
            self.out += bytes([0xD9, n])
        elif n <= 0xFFFF:
            self.out += b"\xda" + n.to_bytes(2, "big")
        else:
            self.out += b"\xdb" + n.to_bytes(4, "big")
        self.out += b

    def bin(self, b):
        n = len(b)
        if n <= 0xFF:
            self.out += bytes([0xC4, n])
        elif n <= 0xFFFF:
            self.out += b"\xc5" + n.to_bytes(2, "big")
        else:
            self.out += b"\xc6" + n.to_bytes(4, "big")
        self.out += b


def _param_id():
    """Burn ParamId: 8 random bytes as lowercase base32hex without padding (13 chars)."""
    alphabet = "0123456789abcdefghijklmnopqrstuv"
    value = int.from_bytes(uuid.uuid4().bytes[:8], "big")
    return "".join(alphabet[(value << 1 >> (60 - 5 * i)) & 31] for i in range(13))


def _crc32(data):
    import zlib
    return zlib.crc32(data) & 0xFFFFFFFF


def head_mpk(kernel: bytes, bias: bytes, n: int) -> bytes:
    w = _Pack()
    w.map(3)
    w.str("metadata")
    w.map(5)
    for k, v in (("float", "f32"), ("int", "i32"), ("format", _RECORDER), ("version", "0.21.0"),
                 ("settings", "FullPrecisionSettings")):
        w.str(k)
        w.str(v)
    w.str("item")
    w.map(1)
    w.str("linear")
    w.map(2)
    for field, data, shape in (("weight", kernel, [FEATURE_DIM, n]), ("bias", bias, [n])):
        w.str(field)
        w.map(2)
        w.str("id")
        w.str(_param_id())
        w.str("param")
        w.map(3)
        w.str("bytes")
        w.bin(data)
        w.str("shape")
        w.array(len(shape))
        for d in shape:
            w.uint(d)
        w.str("dtype")
        w.str("F32")
    w.str("_b")
    w.array(0)
    payload = bytes(w.out)
    header = bytearray(32)
    header[0:8] = b"ACSTHEAD"
    struct.pack_into("<IIII", header, 8, 1, FEATURE_DIM, n, 0)
    struct.pack_into("<I", header, 24, len(payload))
    struct.pack_into("<I", header, 28, _crc32(bytes(header[:28])))
    return bytes(header) + payload


def _head(model_json, weights):
    specs = [w for group in model_json["weightsManifest"] for w in group["weights"]]
    entries, offset = [], 0
    for spec in specs:
        if spec.get("dtype", "float32") != "float32" or spec.get("quantization"):
            raise ValueError("The sound model must hold unquantized float32 weights.")
        size = 4
        for d in spec["shape"]:
            size *= int(d)
        entries.append((spec["name"], spec["shape"], offset, size))
        offset += size
    if offset != len(weights):
        raise ValueError("Sound model weights do not match the manifest.")
    kernel = next((e for e in entries if e[0].endswith("NewHeadDense/kernel")), None)
    bias = next((e for e in entries if e[0].endswith("NewHeadDense/bias")), None)
    if not kernel or not bias or kernel[1][0] != FEATURE_DIM:
        raise ValueError("Cannot find the sound classifier head in the model.")
    n = int(kernel[1][1])
    return weights[kernel[2]:kernel[2] + kernel[3]], weights[bias[2]:bias[2] + bias[3]], n


def tfjs_zip_to_alpkg(raw: bytes, workspace_name: str) -> bytes:
    """audioModelExport.convertTfjsZipToAlpkgBlob: TFJS ZIP -> .alpkg with one model head."""
    with zipfile.ZipFile(io.BytesIO(raw)) as bundle:
        names = {n.split("/")[-1]: n for n in bundle.namelist()}
        model_json = json.loads(bundle.read(names["model.json"]))
        metadata = json.loads(bundle.read(names["metadata.json"]))
        shards = b"".join(bundle.read(names[p.split("/")[-1]])
                          for g in model_json["weightsManifest"] for p in g["paths"])
    labels = [str(x).strip() for x in (metadata.get("wordLabels") or metadata.get("words") or []) if str(x).strip()]
    kernel, bias, n = _head(model_json, shards)
    if n != len(labels):
        raise ValueError("Sound model labels do not match its classifier head.")
    now = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    workspace_id, head_id = str(uuid.uuid4()), str(uuid.uuid4())
    mpk = head_mpk(kernel, bias, n)
    name = _workspace_name(workspace_name)

    def entry(value):
        return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode("utf-8")

    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as bundle:
        bundle.writestr("package.json", entry({"format": "alpkg", "version": 1, "exported_at": now}))
        bundle.writestr("workspace.json", entry({
            "id": workspace_id, "name": name, "tags": [], "created_at": now,
            "workspace_revision": {"id": 1, "at": now}, "head_count": 1}))
        bundle.writestr(f"heads/{head_id}.mpk", mpk)
        bundle.writestr(f"heads/{head_id}.json", entry({
            "head_id": head_id, "workspace_id": workspace_id, "workspace_revision": {"id": 1, "at": now},
            "sha256": hashlib.sha256(mpk).hexdigest(), "n_classes": n, "size_bytes": len(mpk),
            "created_at": now, "labels": labels}))
    return out.getvalue()


def _workspace_name(name):
    return (re.sub(r"\.(zip|alpkg)(?=(\s|$|\())", "", name.strip(), flags=re.I).strip()
            or "sensecraft_audio_workspace")[:128]


def rename_alpkg(raw: bytes, name: str) -> bytes:
    """audioModelExport.renameAlpkgWorkspaceBlob: rewrite workspace.json name only."""
    out = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(raw)) as src, zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as dst:
        names = src.namelist()
        if "package.json" not in names or "workspace.json" not in names:
            raise ValueError("ALPKG is missing package.json or workspace.json.")
        if json.loads(src.read("package.json")).get("format") != "alpkg":
            raise ValueError("Invalid ALPKG package format.")
        for item in names:
            data = src.read(item)
            if item == "workspace.json":
                workspace = json.loads(data)
                workspace["name"] = _workspace_name(name)
                data = json.dumps(workspace, indent=2).encode("utf-8")
            dst.writestr(item, data)
    return out.getvalue()


def is_alpkg(raw: bytes) -> bool:
    try:
        with zipfile.ZipFile(io.BytesIO(raw)) as bundle:
            return "package.json" in bundle.namelist()
    except zipfile.BadZipFile:
        return False


def waveform_cover(path, size=(800, 450)):
    """Cover image for a sound model: waveform of one recorded sample."""
    from PIL import Image, ImageDraw

    values = read_wav(path.read_bytes())
    width, height = size
    image = Image.new("RGB", size, (7, 20, 26))
    draw = ImageDraw.Draw(image)
    step = max(1, len(values) // width)
    peak = max(1e-6, max(abs(v) for v in values))
    mid = height // 2
    for x in range(width):
        chunk = values[x * step:(x + 1) * step] or [0.0]
        top, bottom = max(chunk) / peak, min(chunk) / peak
        draw.line([(x, mid - int(top * mid * 0.85)), (x, mid - int(bottom * mid * 0.85))], fill=(125, 255, 226))
    out = io.BytesIO()
    image.save(out, format="JPEG", quality=88)
    return out.getvalue()

"""Local browser training assets and the handoff to SenseCraft model conversion."""

import base64
import hashlib
import json
import math
import re
import uuid
from urllib.request import urlopen

import training_data as dataset

# Console 6a414c4 package.json, trainModel.vue and Teachable Machine's default MobileNet.
SCRIPTS = {
    "tf.min.js": ("@tensorflow/tfjs@1.3.1", "cacc44b288b5e3362fe388e8058cdb9027e54018725c373d4c8d4831c1cbbd0f"),
    "teachablemachine-image.min.js": ("@teachablemachine/image@0.8.5", "5884abc35431a9f828568f9916fc79a3a4e54c7cccb930458f0eb4b2160bd0c5"),
}
BASE = "https://storage.googleapis.com/tfjs-models/tfjs/mobilenet_v1_0.25_224/"
MODEL_FILE = ".sensecraft-tfjs.json"


def asset(cache, name):
    """Serve only pinned dependencies; no photo or account data goes to the CDN."""
    if name in SCRIPTS:
        package, digest = SCRIPTS[name]
        url = f"https://cdn.jsdelivr.net/npm/{package}/dist/{name}"
        mime = "application/javascript"
    elif name == "model.json":
        url, mime = BASE + name, "application/json"
        digest = "d14c680e069d74143e3771c291cf3fd153ee88b6ea9ee44bfaf84e2008ded44e"
    elif re.fullmatch(r"group(?:[1-9]|[1-4][0-9]|5[0-5])-shard1of1", name):
        url, mime, digest = BASE + name, "application/octet-stream", None
    else:
        raise ValueError("Unknown browser training asset.")
    cache.mkdir(parents=True, exist_ok=True)
    path = cache / name
    if path.is_file():
        raw = path.read_bytes()
    else:
        with urlopen(url, timeout=45) as response:
            raw = response.read()
    if not raw or (digest and hashlib.sha256(raw).hexdigest() != digest):
        raise ValueError("Unexpected browser training dependency.")
    if not path.exists():
        temp = cache / uuid.uuid4().hex
        temp.write_bytes(raw)
        temp.replace(path)
    if name == "teachablemachine-image.min.js":
        # The pinned seedrandom bundle uses eval only to discover the global object.
        # Use the standard equivalent without weakening the collection page's CSP.
        raw = raw.replace(b"(0, eval)('this')", b"globalThis", 1)
    return raw, mime


def snapshot(payload):
    # Lock the exact image bytes and label order, excluding account information.
    labels = payload["classes"]
    if any(len(payload["images"][label]) < 2 or label.isdigit() for label in labels):
        raise ValueError("Use nonnumeric labels with at least two photos each for training and validation.")
    digest = hashlib.sha256(json.dumps(labels).encode())
    for name in labels:
        digest.update(json.dumps(payload["images"][name]).encode())
    return digest.hexdigest()


def validate(model, payload):
    if not isinstance(model, dict) or model.get("snapshot") != snapshot(payload):
        raise ValueError("Photos or labels changed. Train again before converting.")
    metadata, topology = model.get("metadata"), model.get("topology")
    if not isinstance(metadata, dict) or metadata.get("labels") != list(range(len(payload["classes"]))):
        raise ValueError("Model labels do not match the dataset.")
    if not isinstance(topology, dict) or not topology.get("modelTopology") or not topology.get("weightsManifest"):
        raise ValueError("Missing TFJS model topology or weights manifest.")
    validation = model.get("validation")
    if not isinstance(validation, dict) or not all(
        type(validation.get(k)) in (float, int) and math.isfinite(validation[k]) for k in ("accuracy", "loss")
    ):
        raise ValueError("Missing browser validation results.")
    weights = model.get("weights")
    if not isinstance(weights, str) or not weights:
        raise ValueError("Missing trained weights.")
    return base64.b64decode(weights, validate=True)


def save(root, model, payload):
    validate(model, payload)
    dataset.write_json(root / MODEL_FILE, model)

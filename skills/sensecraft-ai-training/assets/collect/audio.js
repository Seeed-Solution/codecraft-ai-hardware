"use strict";

// Console 6a414c4 src/views/train/audioProcessingUtils.js and audioUtils.js:
// 44032-sample segments at 44.1 kHz, Blackman-window DFT into 43 frames x 232 bins.
const SR = 44100, SEGMENT = 44032, FRAMES = 43, BINS = 232, FRAME_LEN = 2048, HOP = 1024;
const SOUND_CUES = ["soundCue0", "soundCue1", "soundCue2", "soundCue3"];
const $ = id => document.getElementById(id);
let collection, current, selectionRevision, connectionLost = false;
let trainingStarted = false, liveModel = null, liveBusy = false;
let micStream = null, micContext = null, micStarting = false, warmupUntil = 0;
let recent = new Float32Array(SEGMENT), recording = [], uploads = Promise.resolve(), cueIndex = 0, lastCueAt = 0;

function element(tag, text, className = "") {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = text;
  return node;
}

function error(message) {
  $("error").hidden = !message;
  $("error").textContent = message || "";
}

function loadRuntime(name) {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = `/runtime/${name}`;
    script.onload = resolve;
    script.onerror = () => reject(new Error(t("runtimeFailed", { name })));
    document.head.append(script);
  });
}

let tables;
function spectrogram(audio) {
  if (!tables) {
    const blackman = new Float32Array(FRAME_LEN);
    for (let i = 0; i < FRAME_LEN; i++) {
      const n = i / FRAME_LEN;
      blackman[i] = 0.42 - 0.5 * Math.cos(2 * Math.PI * n) + 0.08 * Math.cos(4 * Math.PI * n);
    }
    const cos = new Float32Array(FRAME_LEN * BINS), sin = new Float32Array(FRAME_LEN * BINS);
    for (let k = 0; k < BINS; k++) {
      for (let n = 0; n < FRAME_LEN; n++) {
        const angle = (-2 * Math.PI * k * n) / FRAME_LEN;
        cos[k * FRAME_LEN + n] = Math.cos(angle);
        sin[k * FRAME_LEN + n] = Math.sin(angle);
      }
    }
    tables = { blackman, cos, sin };
  }
  const data = new Float32Array(SEGMENT);
  data.set(audio.length >= SEGMENT ? audio.subarray(0, SEGMENT) : audio);
  const out = new Float32Array(FRAMES * BINS);
  const fft = new Float32Array(FRAME_LEN), frame = new Float32Array(HOP), windowed = new Float32Array(FRAME_LEN);
  for (let f = 0; f < FRAMES; f++) {
    if (f === 0) fft.fill(0, 0, HOP);
    else fft.set(frame, 0);
    const start = f * HOP;
    for (let i = 0; i < HOP; i++) frame[i] = start + i < data.length ? data[start + i] : 0;
    fft.set(frame, HOP);
    for (let i = 0; i < FRAME_LEN; i++) windowed[i] = fft[i] * tables.blackman[i];
    for (let k = 0; k < BINS; k++) {
      let re = 0, im = 0;
      const base = k * FRAME_LEN;
      for (let n = 0; n < FRAME_LEN; n++) {
        re += windowed[n] * tables.cos[base + n];
        im += windowed[n] * tables.sin[base + n];
      }
      out[f * BINS + k] = 0.5 * Math.log(re * re + im * im + 1.192092896e-7);
    }
  }
  let sum = 0, sq = 0;
  for (const v of out) sum += v;
  const mean = sum / out.length;
  for (const v of out) sq += (v - mean) * (v - mean);
  const inv = 1 / (Math.sqrt(sq / out.length) + 1e-7);
  for (let i = 0; i < out.length; i++) out[i] = (out[i] - mean) * inv;
  return out;
}

function parseWav(buffer) {
  const view = new DataView(buffer);
  let offset = 12;
  while (offset + 8 <= view.byteLength) {
    const id = String.fromCharCode(...new Uint8Array(buffer, offset, 4));
    const size = view.getUint32(offset + 4, true);
    if (id === "data") {
      const out = new Float32Array(size / 2);
      for (let i = 0; i < out.length; i++) out[i] = view.getInt16(offset + 8 + i * 2, true) / 32768;
      return out;
    }
    offset += 8 + size + (size & 1);
  }
  throw new Error(t("badSample"));
}

// convertFloat32ArrayToWAV: 16-bit mono PCM, negative * 0x8000, positive * 0x7fff.
function wav(samples) {
  const buffer = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(buffer);
  const text = (at, s) => [...s].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  view.setUint32(4, 36 + samples.length * 2, true);
  text(8, "WAVE");
  text(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, SR, true);
  view.setUint32(28, SR * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  text(36, "data");
  view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(44 + i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
  }
  return new Blob([buffer], { type: "audio/wav" });
}

function resample(input, rate) {
  if (rate === SR) return Float32Array.from(input);
  const ratio = SR / rate;
  const out = new Float32Array(Math.floor(input.length * ratio));
  for (let i = 0; i < out.length; i++) {
    const src = i / ratio, lo = Math.floor(src), hi = Math.min(lo + 1, input.length - 1), frac = src - lo;
    out[i] = input[lo] * (1 - frac) + input[hi] * frac;
  }
  return out;
}

function base64(buffer) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result.split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(new Blob([buffer]));
  });
}

function pushRecent(chunk) {
  if (chunk.length >= SEGMENT) {
    recent = chunk.slice(chunk.length - SEGMENT);
  } else {
    recent.copyWithin(0, chunk.length);
    recent.set(chunk, SEGMENT - chunk.length);
  }
}

function drawScope(level) {
  const canvas = $("scope");
  const width = canvas.clientWidth || 720, height = canvas.clientHeight || 400;
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, width, height);
  ctx.strokeStyle = "#338F9F";
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  const step = Math.max(1, Math.floor(recent.length / width));
  for (let x = 0; x < width; x++) {
    let lo = 0, hi = 0;
    for (let i = x * step; i < (x + 1) * step && i < recent.length; i++) {
      lo = Math.min(lo, recent[i]);
      hi = Math.max(hi, recent[i]);
    }
    ctx.moveTo(x, height / 2 - hi * height * 0.45);
    ctx.lineTo(x, height / 2 - lo * height * 0.45);
  }
  ctx.stroke();
  $("rate").textContent = level == null ? "" : `${Math.round(level * 100)}%`;
}

function groupFull(group) {
  return group.samples.length >= group.goal;
}

// Computer microphone: record into the agent's group while collect-record is on.
function onAudio(chunk) {
  pushRecent(chunk);
  let peak = 0;
  for (const v of chunk) peak = Math.max(peak, Math.abs(v));
  drawScope(peak);
  const rec = collection?.recording;
  const group = rec?.on && collection.groups.find(item => item.name === rec.group);
  if (!group || groupFull(group) || performance.now() < warmupUntil || liveModel) {
    recording = [];
    return;
  }
  recording.push(...chunk);
  while (recording.length >= SEGMENT) {
    const segment = Float32Array.from(recording.splice(0, SEGMENT));
    const name = group.name;
    uploads = uploads.then(async () => {
      const response = await fetch(`/capture-sound/${encodeURIComponent(name)}`, { method: "POST", body: wav(segment) });
      if (!response.ok) {
        const details = await response.json().catch(() => null);
        throw new Error(serverError(details, "saveError"));
      }
      await refresh();
    }).catch(err => error(err.message));
  }
}

async function startMic() {
  if (micStream || micStarting || collection?.source !== "computer") return;
  micStarting = true;
  try {
    // audioProcessingUtils.recordAudio constraints: raw mono audio, no voice processing.
    micStream = await navigator.mediaDevices.getUserMedia({ audio: {
      sampleRate: { ideal: SR }, channelCount: 1,
      echoCancellation: false, noiseSuppression: false, autoGainControl: false
    } });
    micContext = new AudioContext({ sampleRate: SR });
    const source = micContext.createMediaStreamSource(micStream);
    const node = micContext.createScriptProcessor(16384, 1, 1);
    node.onaudioprocess = event => onAudio(resample(event.inputBuffer.getChannelData(0), micContext.sampleRate));
    source.connect(node);
    node.connect(micContext.destination);
    warmupUntil = performance.now() + 300;
    $("source").classList.add("live");
    $("source").textContent = t("srcMic");
  } catch {
    stopMic();
    error(t("micUnavailable"));
  } finally {
    micStarting = false;
  }
}

function stopMic() {
  micStream?.getTracks().forEach(track => track.stop());
  micContext?.close();
  micStream = micContext = null;
  $("source").classList.remove("live");
}
window.addEventListener("pagehide", stopMic);

async function deviceWindow() {
  const response = await fetch(`/device-audio?v=${Date.now()}`);
  if (!response.ok) throw new Error(t("waitDeviceMic"));
  const level = Number(response.headers.get("X-Level") || 0);
  recent = new Float32Array(await response.arrayBuffer());
  drawScope(level);
  $("source").classList.add("live");
  $("source").textContent = t("srcDeviceMic");
}

function render() {
  const { groups } = collection;
  $("total").textContent = groups.reduce((n, group) => n + group.samples.length, 0);
  if (collection.source === "device" && collection.live?.error) {
    $("cue").textContent = t(collection.live.firmware ? "firmwareRequired" : "deviceMicError");
  }
  const rec = collection.recording;
  const active = rec?.on && groups.find(group => group.name === rec.group);
  $("cue").hidden = !active && !(collection.source === "device" && collection.live?.error);
  if (active && Date.now() - lastCueAt > 3000) {
    lastCueAt = Date.now();
    cueIndex++;
  }
  if (active) {
    $("cue").textContent = active.noise ? t("cueNoise") : t(SOUND_CUES[cueIndex % SOUND_CUES.length]);
    $("status").textContent = `${active.samples.length} / ${active.goal}`;
  } else if (!liveModel) {
    $("status").textContent = "";
  }
  $("groups").replaceChildren(...groups.map((group, index) => {
    const row = element("div", "", "group");
    row.setAttribute("aria-current", group === current ? "true" : "false");
    const info = element("div", "");
    const head = element("div", "", "row");
    head.append(element("strong", group.noise ? t("noiseGroup") : group.name), element("small", `${group.samples.length} / ${group.goal}`));
    const progress = document.createElement("progress");
    progress.max = group.goal;
    progress.value = group.samples.length;
    progress.setAttribute("aria-label", group.name);
    info.append(head, progress);
    row.append(element("span", String(index + 1).padStart(2, "0"), "index"), info);
    return row;
  }));
  $("groupName").textContent = current.noise ? t("noiseGroup") : current.name;
  $("count").textContent = plural("samples", current.samples.length);
  $("empty").hidden = current.samples.length > 0;
  $("photos").replaceChildren(...current.samples.map((sample, i) => {
    const tile = element("div", "", "photo");
    const canvas = document.createElement("canvas");
    canvas.className = "wave";
    tile.append(canvas, element("span", String(i + 1).padStart(3, "0")));
    drawTile(canvas, sample.url);
    return tile;
  }).reverse());
  if (!liveModel) $("hint").textContent = `${t("hintSound")} ${t("trainingAuto")}`;
  if (collection.trained && collection.validation && !trainingStarted) {
    notice(t("localReadyTitle"), t("localReadySoundAcc", { acc: (collection.validation.accuracy * 100).toFixed(1) }), true);
  } else if (!trainingStarted) {
    $("notice").hidden = true;
  }
  $("auth").hidden = !collection.auth;
  if (collection.auth) $("authLink").href = collection.auth;
  maybeAutoTrain();
  maybeStartLive();
}

const tileCache = new Map();
async function drawTile(canvas, url) {
  let audio = tileCache.get(url);
  if (!audio) {
    const response = await fetch(url);
    if (!response.ok) return;
    audio = parseWav(await response.arrayBuffer());
    tileCache.set(url, audio);
  }
  const width = canvas.width = 140, height = canvas.height = 105;
  const ctx = canvas.getContext("2d");
  ctx.strokeStyle = "#338F9F";
  ctx.beginPath();
  const step = Math.floor(audio.length / width);
  for (let x = 0; x < width; x++) {
    let lo = 0, hi = 0;
    for (let i = x * step; i < (x + 1) * step; i++) {
      lo = Math.min(lo, audio[i]);
      hi = Math.max(hi, audio[i]);
    }
    ctx.moveTo(x, height / 2 - hi * height * 0.45);
    ctx.lineTo(x, height / 2 - lo * height * 0.45);
  }
  ctx.stroke();
}

function followSelection() {
  const { selection, groups } = collection;
  if (!selection || selection.revision === selectionRevision) return;
  const selected = groups.find(group => group.name === selection.group);
  if (selected) {
    current = selected;
    selectionRevision = selection.revision;
  }
}

async function refresh() {
  const response = await fetch("/collection");
  if (!response.ok) {
    const details = await response.json().catch(() => null);
    throw new Error(serverError(details, "cannotRead"));
  }
  const next = await response.json();
  if (connectionLost) {
    connectionLost = false;
    error("");
  }
  collection = next;
  current = next.groups.find(group => group.name === current?.name) || next.groups[0];
  followSelection();
  render();
}

async function trainSound(progress) {
  progress(t("checkingSamples"));
  const response = await fetch("/audio-input");
  const input = await response.json();
  if (!response.ok) throw new Error(serverError(input, "needSamples"));
  progress(t("loadingRuntime"));
  if (!window.tf) await loadRuntime("tf.min.js");
  if (!window.speechCommands) await loadRuntime("speech-commands.min.js");
  await tf.ready();
  const origin = location.origin;
  // audioClassification.vue: BROWSER_FFT recognizer, transfer head on the 18-word base model.
  const recognizer = speechCommands.create("BROWSER_FFT", undefined,
    `${origin}/runtime/sound/model.json`, `${origin}/runtime/sound/metadata.json`);
  await recognizer.ensureModelLoaded();
  const transfer = recognizer.createTransfer(`sensecraft_${Date.now()}`);
  const spectrograms = {};
  for (const [i, group] of input.classes.entries()) {
    const label = input.labels[i];
    spectrograms[group] = [];
    for (const [j, url] of input.samples[group].entries()) {
      progress(t("preparingSound", { label: i ? group : t("noiseGroup"), i: j + 1, n: input.samples[group].length }));
      const sample = await fetch(url);
      if (!sample.ok) throw new Error(t("badSample"));
      const audio = parseWav(await sample.arrayBuffer());
      const spec = spectrogram(audio);
      transfer.dataset.addExample({ label, spectrogram: { data: spec, frameSize: BINS }, rawAudio: { data: audio, sampleRateHz: SR } });
      spectrograms[group].push(await base64(spec.buffer));
    }
  }
  if (transfer.collateTransferWords) transfer.collateTransferWords();
  let validation;
  await transfer.train({
    epochs: input.epochs, validationSplit: 0.15, callback: {
      onEpochEnd: async (epoch, logs) => {
        validation = { accuracy: logs.val_acc ?? logs.acc, loss: logs.val_loss ?? logs.loss };
        progress(t("epoch", { i: epoch + 1, n: input.epochs }));
      }
    }
  });
  await transfer.model.save({
    async save(artifacts) {
      const { weightData, weightSpecs, ...topology } = artifacts;
      topology.weightsManifest = [{ paths: ["./model.weights.bin"], weights: weightSpecs }];
      const body = JSON.stringify({
        snapshot: input.snapshot, labels: input.labels, topology, weights: await base64(weightData),
        validation, spectrograms, pretrainedClasses: recognizer.wordLabels(), epochs: input.epochs,
        tfjsVersion: tf.version.tfjs
      });
      const saved = await fetch("/audio-model", { method: "POST", body, headers: { "Content-Type": "application/json" } });
      if (!saved.ok) {
        const details = await saved.json().catch(() => null);
        throw new Error(serverError(details, "saveError"));
      }
      return { modelArtifactsInfo: { dateSaved: new Date(), modelTopologyType: "JSON" } };
    }
  });
  return validation;
}

// Training runs right after the last sample; say so on the page so it never looks idle.
function notice(title, text, done = false) {
  $("notice").hidden = false;
  $("notice").classList.toggle("done", done);
  $("noticeTitle").textContent = title;
  $("training").textContent = text;
}

function maybeAutoTrain() {
  if (trainingStarted || collection.trained || !collection.groups.every(groupFull)) return;
  if (collection.recording?.on) return;
  trainingStarted = true;
  const title = t("autoTrainingTitle");
  notice(title, t("checkingSamples"));
  uploads.then(() => trainSound(message => notice(title, message))).then(validation => {
    notice(t("localReadyTitle"), t("localReadySoundAcc", { acc: ((validation?.accuracy ?? 0) * 100).toFixed(1) }), true);
    trainingStarted = false;
    return refresh();
  }).catch(err => {
    $("notice").hidden = true;
    error(`${t("trainingFailed")} ${err.message}`);
  });
}

// Live recognition: Console device inference path (44032-sample window, 50% hop).
async function maybeStartLive() {
  if (!collection.trained || liveModel || liveBusy) return;
  liveBusy = true;
  try {
    if (!window.tf) await loadRuntime("tf.min.js");
    await tf.ready();
    liveModel = await tf.loadLayersModel(`${location.origin}/preview-sound/model.json?v=${Date.now()}`);
    $("live").hidden = false;
    $("hint").textContent = t("hintSoundLive");
    setInterval(predict, 500);
  } catch (err) {
    error(t("modelFailedSound", { msg: err.message }));
  } finally {
    liveBusy = false;
  }
}

let predicting = false;
async function predict() {
  if (predicting || !liveModel) return;
  predicting = true;
  try {
    const spec = spectrogram(recent);
    const scores = tf.tidy(() => liveModel.predict(tf.tensor4d(spec, [1, FRAMES, BINS, 1])).dataSync());
    const names = collection.groups.map(group => group.noise ? t("noiseGroup") : group.name);
    // Rows keep the group order; only the bars and percentages change.
    const items = names.map((name, index) => ({ name, p: scores[index] || 0 }));
    const top = items.reduce((best, item) => (item.p > best.p ? item : best), items[0]);
    $("scores").replaceChildren(...items.map(item => {
      const row = element("div", "", item === top ? "score top" : "score");
      const track = document.createElement("i");
      const fill = document.createElement("u");
      fill.style.width = `${Math.round(item.p * 100)}%`;
      track.append(fill);
      row.append(element("b", item.name), element("span", `${Math.round(item.p * 100)}%`), track);
      return row;
    }));
    $("top").textContent = `${top.name}  ${Math.round(top.p * 100)}%`;
    $("status").textContent = t("listening");
  } finally {
    predicting = false;
  }
}

async function tick() {
  if (collection?.source === "computer") startMic();
  if (collection?.source === "device") {
    try {
      await deviceWindow();
    } catch {
      $("source").classList.remove("live");
      $("source").textContent = t("waitDeviceMic");
    }
  }
  setTimeout(tick, 400);
}

async function watch() {
  if (!document.hidden) {
    try {
      await refresh();
    } catch (err) {
      error(t("connectionLost", { msg: err.message }));
      connectionLost = true;
    }
  }
  setTimeout(watch, 1500);
}
watch().then(tick);

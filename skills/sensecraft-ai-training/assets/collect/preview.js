"use strict";

const $ = id => document.getElementById(id);
const view = $("view");
let collection, model, running = false, inferring = false, timer, stream;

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

function paint(bitmap) {
  const width = view.clientWidth || 720;
  const height = view.clientHeight || 720;
  view.width = width;
  view.height = height;
  const ctx = view.getContext("2d");
  ctx.fillStyle = "#F5F5F5";
  ctx.fillRect(0, 0, width, height);
  const scale = Math.min(width / bitmap.width, height / bitmap.height);
  const w = bitmap.width * scale;
  const h = bitmap.height * scale;
  ctx.drawImage(bitmap, (width - w) / 2, (height - h) / 2, w, h);
}

// Rows keep the label order; only the bars and percentages change.
function renderScores(predictions) {
  const names = model ? model.getClassLabels() : [];
  const items = names.map(name => {
    const hit = predictions.find(item => item.className === name) || { probability: 0 };
    return { name, probability: hit.probability };
  });
  const top = items.reduce((best, item) => (!best || item.probability > best.probability ? item : best), null);
  $("scores").replaceChildren(...items.map(item => {
    const row = document.createElement("div");
    row.className = item === top && item.probability > 0 ? "score top" : "score";
    const label = document.createElement("b");
    label.textContent = item.name;
    const value = document.createElement("span");
    value.textContent = `${Math.round(item.probability * 100)}%`;
    const track = document.createElement("i");
    const fill = document.createElement("u");
    fill.style.width = `${Math.round(item.probability * 100)}%`;
    track.append(fill);
    row.append(label, value, track);
    return row;
  }));
  $("top").textContent = top && top.probability > 0 ? `${top.name}  ${Math.round(top.probability * 100)}%` : "";
}

// The agent starts the Device Flow; the page only shows its approval link.
async function watchAuth() {
  try {
    const response = await fetch("/collection");
    const url = response.ok ? (await response.json()).auth : null;
    $("auth").hidden = !url;
    if (url) $("authLink").href = url;
  } catch {
    // The collection server stopped; the preview keeps showing the last state.
  }
  setTimeout(watchAuth, 3000);
}

async function classify(bitmap) {
  const size = model.getMetadata().imageSize || 224;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const side = Math.min(bitmap.width, bitmap.height);
  canvas.getContext("2d").drawImage(
    bitmap, (bitmap.width - side) / 2, (bitmap.height - side) / 2, side, side, 0, 0, size, size
  );
  return model.predict(canvas);
}

function cameraVideo() {
  if (grab.video) return grab.video;
  const video = document.createElement("video");
  video.playsInline = true;
  video.muted = true;
  video.autoplay = true;
  video.setAttribute("aria-hidden", "true");
  video.style.cssText = "position:fixed;width:2px;height:2px;opacity:0;pointer-events:none";
  document.body.append(video);
  grab.video = video;
  return video;
}

async function grab() {
  if (collection.source === "computer") {
    if (!stream) stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    const video = cameraVideo();
    if (video.srcObject !== stream) {
      video.srcObject = stream;
      await video.play();
    }
    if (video.readyState < 2) throw new Error(t("waitComputerCamera"));
    return createImageBitmap(video);
  }
  const response = await fetch(`/live.jpg?v=${Date.now()}`);
  if (!response.ok) {
    throw new Error(t("waitDeviceCamera"));
  }
  return createImageBitmap(await response.blob());
}

async function tick() {
  if (!running) return;
  let bitmap;
  try {
    bitmap = await grab();
    paint(bitmap);
    $("source").textContent = t(collection.source === "device" ? "watcherCamera" : "computerCamera");
    $("source").classList.add("live");
    error("");
    if (collection.task === "classification" && model && !inferring) {
      inferring = true;
      const shot = bitmap;
      bitmap = null;
      classify(shot).then(renderScores).catch(err => error(err.message)).finally(() => {
        shot.close();
        inferring = false;
      });
    }
  } catch (err) {
    error(err.message);
  } finally {
    bitmap?.close();
  }
  if (running) timer = setTimeout(tick, collection.source === "device" ? 280 : 60);
}

async function loadModel() {
  if (collection.task !== "classification" || !collection.trained) return;
  if (!window.tf) await loadRuntime("tf.min.js");
  if (!window.tmImage) await loadRuntime("teachablemachine-image.min.js");
  await tf.setBackend("cpu");
  await tf.ready();
  model = await tmImage.load(`${location.origin}/preview/model.json`, `${location.origin}/preview/metadata.json`);
  renderScores(model.getClassLabels().map(name => ({ className: name, probability: 0 })));
}

async function start() {
  const response = await fetch("/collection");
  collection = await response.json();
  if (!response.ok) throw new Error(serverError(collection, "readCollectionFailed"));
  if (!["computer", "device"].includes(collection.source)) {
    throw new Error(t("previewNeedsCamera"));
  }
  running = true;
  $("toggle").textContent = t("stopPreview");
  $("toggle").disabled = false;
  tick();
  try {
    await loadModel();
  } catch (err) {
    error(t("modelFailed", { msg: err.message }));
  }
}

function stop() {
  running = false;
  clearTimeout(timer);
  stream?.getTracks().forEach(track => track.stop());
  stream = null;
  grab.video?.remove();
  grab.video = null;
  $("source").classList.remove("live");
  $("source").textContent = t("idle");
  $("toggle").textContent = t("startPreview");
  try {
    model?.dispose?.();
  } catch {
    // tmImage.load() models have no truncated base model, so dispose() throws.
  }
  model = null;
}

$("toggle").onclick = async () => {
  $("toggle").disabled = true;
  error("");
  try {
    if (running) stop();
    else await start();
  } catch (err) {
    error(err.message);
  } finally {
    $("toggle").disabled = false;
  }
};

window.addEventListener("pagehide", stop);
watchAuth();
start().catch(err => {
  error(err.message);
  $("toggle").disabled = false;
  if (!running) $("toggle").textContent = t("startPreview");
});

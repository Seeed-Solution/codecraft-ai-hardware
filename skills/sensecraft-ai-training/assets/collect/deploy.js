"use strict";

// website-sensecraft-console@6a414c4: src/utils/rc2ModelDeploy.js (RC2 cross-window deploy v3)
// and src/vendor/alpkg/device.js (AcousticsLab importer, protocol v1).
const RC2 = { channel: "rc2-model-deploy", version: 3, capability: "auto-enable-inference" };
const ALPKG = { ns: "alpkg-importer", v: 1, chunk: 4 * 1024 * 1024 };
const RETRY_MS = 2000, CLOSED_MS = 500, TIMEOUT_MS = 10 * 60 * 1000;
const $ = id => document.getElementById(id);
let plan, blob, running = false;

function sessionId() {
  return crypto.randomUUID ? crypto.randomUUID() : `rc2-${Date.now()}-${Math.random().toString(36).slice(2, 12)}`;
}

function isIp(host) {
  const parts = host.split(".");
  return (parts.length === 4 && parts.every(p => p !== "" && Number.isInteger(+p) && +p >= 0 && +p <= 255))
    || (host.startsWith("[") && host.endsWith("]") && host.includes(":"));
}

function trustedOrigins(origin) {
  const trusted = new Set([origin]);
  const url = new URL(origin);
  if (url.protocol === "http:" && isIp(url.hostname)) {
    url.protocol = "https:";
    trusted.add(url.origin);
  }
  return trusted;
}

function watch(popup, fail) {
  const closed = setInterval(() => popup.closed && fail(new Error(t("deployTabClosed"))), CLOSED_MS);
  const timeout = setTimeout(() => fail(new Error(t("deployTimeout"))), TIMEOUT_MS);
  return () => {
    clearInterval(closed);
    clearTimeout(timeout);
  };
}

function deployRknn(origin, file, progress) {
  const session = sessionId();
  const hash = new URLSearchParams({ deploySession: session, sourceOrigin: location.origin });
  // No noopener: the device page answers through window.opener.postMessage.
  const popup = window.open(`${origin}/ai-inference#${hash}`, "_blank");
  if (!popup) return Promise.reject(new Error(t("popupBlocked")));
  const trusted = trustedOrigins(origin);
  let target = origin, confirmed = false, acknowledged = false, settled = false, retry, stop;
  return new Promise((resolve, reject) => {
    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      clearInterval(retry);
      stop();
      window.removeEventListener("message", onMessage);
      fn(value);
    };
    const fail = err => finish(reject, err);
    const send = () => {
      if (settled || acknowledged || !confirmed) return;
      popup.postMessage({
        channel: RC2.channel, version: RC2.version, type: "deploy-request", sessionId: session, file,
        manifest: {
          fileName: file.name, size: file.size, type: file.type || "", lastModified: file.lastModified || Date.now(),
          modelConfig: plan.modelConfig
        }
      }, target);
    };
    function onMessage(event) {
      const msg = event.data;
      if (settled || event.source !== popup || !msg || msg.channel !== RC2.channel || msg.sessionId !== session) return;
      if (!trusted.has(event.origin)) return;
      if (msg.version !== RC2.version) return fail(new Error(t("deviceOutdated")));
      if (msg.type === "ready" && !acknowledged) {
        if (!Array.isArray(msg.capabilities) || !msg.capabilities.includes(RC2.capability)) {
          return fail(new Error(t("deviceOutdated")));
        }
        target = event.origin;
        confirmed = true;
        progress(t("deploySending"));
        return send();
      }
      if (!confirmed || event.origin !== target) return;
      if (msg.type === "status") {
        acknowledged = true;
        const pct = Number(msg.progress);
        progress(Number.isFinite(pct) ? `${t("deployInstalling")} ${Math.round(pct)}%` : t("deployInstalling"));
        return;
      }
      if (msg.type !== "result") return;
      acknowledged = true;
      if (msg.status === "success" && msg.inferenceEnabled === true && msg.inferenceModel === file.name) {
        return finish(resolve, { fileName: file.name, inferenceModel: msg.inferenceModel });
      }
      if (msg.status === "success") return fail(new Error("inference-enable-failed"));
      if (msg.status === "cancelled") return fail(new Error("deploy cancelled"));
      fail(new Error(msg.message || msg.code || "deploy failed"));
    }
    window.addEventListener("message", onMessage);
    retry = setInterval(send, RETRY_MS);
    stop = watch(popup, fail);
  });
}

function deployAlpkg(origin, data, name, progress) {
  const session = sessionId();
  const url = new URL(`${origin}/extension/alpkg/import`);
  url.searchParams.set("to", `${origin}/extension/acousticslab/workspaces`);
  url.hash = `o=${encodeURIComponent(location.origin)}&s=${session}`;
  const child = window.open(url.href, "_blank");
  if (!child) return Promise.reject(new Error(t("popupBlocked")));
  const expected = new URL(origin);
  let target = origin, pinned = false, streaming = false, settled = false, stop;
  // Pin the device tab origin on the first authenticated message: same host, scheme may only upgrade.
  const accept = from => {
    if (pinned) return from === target;
    if (from !== target) {
      const got = new URL(from);
      if (got.hostname !== expected.hostname) return false;
      if (expected.protocol === "https:" && got.protocol === "http:") return false;
      target = from;
    }
    pinned = true;
    return true;
  };
  const post = (msg, transfer = []) => {
    if (!child.closed) child.postMessage({ ns: ALPKG.ns, v: ALPKG.v, session, ...msg }, target, transfer);
  };
  return new Promise((resolve, reject) => {
    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      stop();
      window.removeEventListener("message", onMessage);
      fn(value);
    };
    const fail = err => finish(reject, err);
    async function stream() {
      post({ type: "begin", name, size: data.size });
      let seq = 0;
      for (let off = 0; off < data.size; off += ALPKG.chunk) {
        if (settled) return;
        if (child.closed) throw new Error(t("deployTabClosed"));
        const buffer = await data.slice(off, Math.min(off + ALPKG.chunk, data.size)).arrayBuffer();
        post({ type: "chunk", seq: seq++, buffer }, [buffer]);
      }
      post({ type: "end" });
    }
    function onMessage(event) {
      const d = event.data;
      if (!d || d.ns !== ALPKG.ns || d.v !== ALPKG.v || d.session !== session || !accept(event.origin)) return;
      if (d.type === "ready" && !streaming) {
        streaming = true;
        progress(t("deploySending"));
        stream().catch(fail);
      } else if (d.type === "progress") {
        progress(t("deployInstalling"));
      } else if (d.type === "done") {
        finish(resolve, d.summary || {});
      } else if (d.type === "error") {
        fail(new Error(typeof d.message === "string" && d.message ? d.message : "import failed"));
      }
    }
    window.addEventListener("message", onMessage);
    stop = watch(child, fail);
  });
}

async function report(result) {
  await fetch("/result", { method: "POST", body: JSON.stringify(result), headers: { "Content-Type": "application/json" } });
}

function error(message) {
  $("error").hidden = !message;
  $("error").textContent = message || "";
}

$("deploy").addEventListener("click", () => {
  if (running || !blob) return;
  running = true;
  error("");
  $("deploy").disabled = true;
  const progress = text => { $("status").textContent = text; };
  progress(t("deployOpening"));
  // The device tab must open synchronously inside this click.
  const job = plan.kind === "rknn"
    ? deployRknn(plan.origin, new File([blob], plan.fileName, { type: "application/octet-stream", lastModified: Date.now() }), progress)
    : deployAlpkg(plan.origin, blob, plan.fileName, progress);
  job.then(async summary => {
    progress(t("deployDoneTest"));
    // RKNN results stay on /ai-inference; ALPKG lands on the Acoustics Lab workspace (deployRknn / deployAlpkg).
    $("testLink").href = plan.kind === "rknn" ? `${plan.origin}/ai-inference` : `${plan.origin}/extension/acousticslab/workspaces`;
    $("testLink").hidden = false;
    await report({ ok: true, summary });
  }).catch(async err => {
    progress("");
    error(`${t("deployFailed")} ${err.message}`);
    running = false;
    $("deploy").disabled = false;
    await report({ ok: false, error: String(err.message || err) });
  });
});

(async () => {
  try {
    plan = await (await fetch("/plan")).json();
    $("model").textContent = plan.name;
    $("details").textContent = `${plan.fileName} · ${plan.classes.join(", ")} · ${plan.origin}`;
    const response = await fetch("/model");
    if (!response.ok) throw new Error(t("cannotRead"));
    blob = await response.blob();
    $("deploy").disabled = false;
  } catch (err) {
    error(err.message);
  }
})();

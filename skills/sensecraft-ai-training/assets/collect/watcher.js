"use strict";

function loadRuntime(name) {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = `/runtime/${name}`;
    script.onload = resolve;
    script.onerror = () => reject(new Error(`Could not load ${name}. Check the local training server and network.`));
    document.head.append(script);
  });
}

function encodeWeights(buffer) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result.split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(new Blob([buffer]));
  });
}

async function trainWatcher(progress) {
  progress("Checking photos…");
  const response = await fetch("/watcher-input");
  const input = await response.json();
  if (!response.ok) throw new Error(input.error);

  progress("Loading the local training runtime…");
  if (!window.tf) await loadRuntime("tf.min.js");
  if (!window.tmImage) await loadRuntime("teachablemachine-image.min.js");
  await tf.setBackend("cpu");
  await tf.ready();
  // Console trainModel.vue uses class indices, not alphabetically sorted names.
  const labels = input.classes.map((_, index) => index);
  const model = await tmImage.createTeachable({ labels }, {
    checkpointUrl: `${location.origin}/runtime/model.json`, trainingLayer: "conv_pw_13_relu"
  });
  await model.prepareDataset();
  const canvas = document.createElement("canvas");
  const size = model._metadata.imageSize;
  canvas.width = canvas.height = size;
  const context = canvas.getContext("2d");
  for (const [i, label] of input.classes.entries()) {
    const images = input.images[label];
    for (const [j, source] of images.entries()) {
      progress(`${label} · Preparing ${j + 1} / ${images.length}`);
      const img = new Image();
      img.src = source;
      await img.decode();
      const side = Math.min(img.width, img.height);
      context.drawImage(img, (img.width - side) / 2, (img.height - side) / 2, side, side, 0, 0, size, size);
      await model.addExample(i, canvas);
    }
  }

  model.prepare();
  const { trainEpochs: epochs, trainLearningRate: learningRate, trainBatchSize: batchSize } = input.mainfest.appdata;
  let validation;
  const trained = await model.train({ denseUnits: 100, epochs, learningRate, batchSize }, {
    onEpochEnd(epoch, logs) {
      validation = { accuracy: logs.val_acc, loss: logs.val_loss };
      progress(`Training · Epoch ${epoch + 1} / ${epochs}`);
    }
  });
  try {
    // Keep the two TFJS multipart components local until conversion is authorized.
    await trained.save({
      async save(artifacts) {
        const { weightData, weightSpecs, ...topology } = artifacts;
        topology.weightsManifest = [{ paths: ["./model.weights.bin"], weights: weightSpecs }];
        await post("/watcher-model", JSON.stringify({
          snapshot: input.snapshot, metadata: model._metadata, topology,
          weights: await encodeWeights(weightData), validation
        }), { "Content-Type": "application/json" });
        return { modelArtifactsInfo: tf.io.getModelArtifactsInfoForJSON(artifacts) };
      }
    });
    return validation;
  } finally {
    trained.dispose();
  }
}

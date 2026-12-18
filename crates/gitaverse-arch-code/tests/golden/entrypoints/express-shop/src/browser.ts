// A web worker of the front end: not a queue consumer.
const worker = new Worker('thumbnails.js');
worker.postMessage({ size: 64 });

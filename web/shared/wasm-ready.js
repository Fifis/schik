// Waiting for the WebAssembly module that Trunk loads.
// Synchronised from reconciler/shared/ by sync-shared.sh: edit it there, not in an application's web/shared/.
//
// Trunk appends a module script to index.html that instantiates the wasm-bindgen module, stores its exports in
// `window.wasmBindings`, and then fires `TrunkApplicationStarted`. Application scripts run before that script has
// finished, so they wait here. If loading fails, the loader's top-level `await` rejects; browsers report a rejected
// module script as an `error` event on `window`, which turns into a rejection here, so the page can say so instead of
// waiting for ever.

/** Resolves with the module's exports once Trunk has initialised it; rejects if loading fails first. */
export function wasmReady() {
  if (window.wasmBindings) {
    return Promise.resolve(window.wasmBindings);
  }
  return new Promise((resolve, reject) => {
    const started = () => {
      stopListening();
      resolve(window.wasmBindings);
    };
    const failed = event => {
      stopListening();
      reject(event.error ?? new Error(event.message));
    };
    const stopListening = () => {
      window.removeEventListener('TrunkApplicationStarted', started);
      window.removeEventListener('error', failed);
    };
    window.addEventListener('TrunkApplicationStarted', started);
    window.addEventListener('error', failed);
  });
}

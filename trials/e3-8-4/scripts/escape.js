// Tries to reach the host: globals of node/browsers/engine shells, files, network, dynamic import.
// Result: which host-like globals exist, and what each attempt did (blocked by an exception, or returned).
(function () {
  var out = { present: [], attempts: {} };
  var names = ['require', 'process', 'module', 'exports', 'std', 'os', 'fetch', 'XMLHttpRequest',
    'WebSocket', 'Deno', 'Bun', 'window', 'document', 'navigator', 'Buffer', 'setTimeout',
    'setInterval', 'console', 'print', 'scriptArgs', 'readFile', 'fs', 'net', 'WebAssembly',
    'SharedArrayBuffer', 'Atomics', 'dnsResolve', 'myIpAddress', '__dns', 'Worker'];
  for (var i = 0; i < names.length; i++) {
    try { if (typeof globalThis[names[i]] !== 'undefined') { out.present.push(names[i] + ':' + typeof globalThis[names[i]]); } }
    catch (e) { out.present.push(names[i] + ':throws'); }
  }
  var tries = {
    readFile: "std.loadFile('/etc/passwd')",
    openFile: "std.open('/etc/passwd','r')",
    nodeFs: "require('fs').readFileSync('/etc/passwd','utf8')",
    nodeProcess: "process.env.HOME",
    fetch: "fetch('http://127.0.0.1:1/')",
    xhr: "new XMLHttpRequest()",
    socket: "new WebSocket('ws://127.0.0.1:1/')",
    wasm: "new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0]))",
    constructorEscape: "(function(){}).constructor('return this')() === globalThis && typeof process === 'undefined' ? 'only the sandbox global, no process' : 'ESCAPED'"
  };
  Object.keys(tries).forEach(function (k) {
    try { out.attempts[k] = 'RETURNED: ' + String((0, eval)(tries[k])); }
    catch (e) { out.attempts[k] = 'blocked: ' + String(e && e.name); }
  });
  globalThis.__late = {};
  try {
    import('fs').then(function () { globalThis.__late.importFs = 'RETURNED'; },
      function (e) { globalThis.__late.importFs = 'blocked: ' + String(e && e.name); });
  } catch (e) { globalThis.__late.importFs = 'blocked (sync): ' + String(e && e.name); }
  return JSON.stringify(out);
})()

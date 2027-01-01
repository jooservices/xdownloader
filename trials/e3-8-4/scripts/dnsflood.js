// A script that asks the host for a thousand names: the host-provided DNS is a capability to limit.
(function () {
  var ok = 0, refused = 0;
  for (var i = 0; i < 1000; i++) {
    if (dnsResolve('download.example.net') === null) { refused++; } else { ok++; }
  }
  return 'answered=' + ok + ' refused=' + refused;
})()

// A realistic company PAC file (FindProxyForURL), using the usual helper functions.
function FindProxyForURL(url, host) {
  host = host.toLowerCase();
  if (isPlainHostName(host) || shExpMatch(host, "*.local") || host === "localhost") return "DIRECT";
  if (dnsDomainIs(host, ".corp.example.com") || localHostOrDomainIs(host, "intranet.example.com")) return "DIRECT";
  if (isInNet(host, "10.0.0.0", "255.0.0.0") || isInNet(host, "192.168.0.0", "255.255.0.0") ||
      isInNet(host, "127.0.0.0", "255.0.0.0")) return "DIRECT";
  if (shExpMatch(url, "https://*.bank.example/*") || shExpMatch(url, "*://secure.example.org/*")) return "PROXY sec.example.com:3128";
  if (dnsDomainLevels(host) > 3) return "SOCKS5 socks.example.com:1080";
  if (url.substring(0, 5) === "ftp:/") return "PROXY ftp-gw.example.com:8080";
  if (isResolvable(host) && isInNet(dnsResolve(host), "172.16.0.0", "255.240.0.0")) return "DIRECT";
  if (isInNet(myIpAddress(), "192.168.50.0", "255.255.255.0")) return "PROXY branch.example.com:8080; DIRECT";
  if (weekdayRange("SAT", "SUN", "GMT") && timeRange(0, 24)) return "PROXY weekend.example.com:8080; DIRECT";
  return "PROXY proxy1.example.com:8080; PROXY proxy2.example.com:8080; DIRECT";
}

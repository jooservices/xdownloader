// The standard PAC helper functions (Netscape 1996 + the common Microsoft additions), written in
// plain JavaScript. The host provides only dnsResolve(host) and myIpAddress().
function isPlainHostName(host) { return host.indexOf('.') === -1; }
function dnsDomainIs(host, domain) {
  return host.length >= domain.length && host.substring(host.length - domain.length) === domain;
}
function localHostOrDomainIs(host, hostdom) {
  return host === hostdom || (host.indexOf('.') === -1 && hostdom.substring(0, host.length + 1) === host + '.');
}
function isResolvable(host) { return dnsResolve(host) !== null; }
function isInNet(ip, pattern, mask) {
  if (ip === null || !/^\d+\.\d+\.\d+\.\d+$/.test(ip)) { ip = dnsResolve(ip); }
  if (ip === null) { return false; }
  var a = ip.split('.'), p = pattern.split('.'), m = mask.split('.');
  for (var i = 0; i < 4; i++) {
    if ((parseInt(a[i], 10) & parseInt(m[i], 10)) !== (parseInt(p[i], 10) & parseInt(m[i], 10))) { return false; }
  }
  return true;
}
function dnsDomainLevels(host) { return host.split('.').length - 1; }
function shExpMatch(str, shexp) {
  var re = '^' + shexp.replace(/[.+^${}()|\\\[\]]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$';
  return new RegExp(re).test(str);
}
var __days = ['SUN', 'MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT'];
function weekdayRange(a, b, gmt) {
  var d = new Date(), day = (gmt === 'GMT' || b === 'GMT') ? d.getUTCDay() : d.getDay();
  var s = __days.indexOf(a), e = (b && b !== 'GMT') ? __days.indexOf(b) : s;
  return s <= e ? (day >= s && day <= e) : (day >= s || day <= e);
}
function timeRange(h1, h2) { var h = new Date().getHours(); return h >= h1 && h < h2; }
function dateRange() { return true; }
function alert(msg) { }

/**
 * Deterministic generator for the 20 JavaScript-scanning benchmark pages (p01..p20)
 * and 8 adversarial security probe pages (sec01..sec08) for XDWL-362 (E8.2.3).
 */

export function buildPages(siteOrigin, canaryOrigin) {
  const mk = (path) => `${siteOrigin}${path}`;

  const pages = [
    {
      id: "p01-static-baseline",
      kind: "good",
      description: "Static HTML baseline (a[href], img[src], video[src])",
      expectedLinks: [
        mk("/files/p01-archive.zip"),
        mk("/files/p01-cover.png"),
        mk("/files/p01-clip.mp4"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p01 static baseline</title></head>
<body>
  <a href="/files/p01-archive.zip">archive</a>
  <img src="/files/p01-cover.png" alt="cover">
  <video src="/files/p01-clip.mp4"></video>
</body></html>`,
    },
    {
      id: "p02-create-element",
      kind: "good",
      description: "Links created synchronously via document.createElement",
      expectedLinks: [
        mk("/files/p02-one.zip"),
        mk("/files/p02-two.tar.gz"),
        mk("/files/p02-three.png"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p02 createElement</title></head>
<body>
  <div id="root"></div>
  <script>
    const root = document.getElementById("root");
    const a1 = document.createElement("a");
    a1.setAttribute("href", "/files/p02-one.zip");
    a1.textContent = "one";
    root.appendChild(a1);
    const a2 = document.createElement("a");
    a2.href = "/files/p02-two.tar.gz";
    a2.textContent = "two";
    root.appendChild(a2);
    const img = document.createElement("img");
    img.setAttribute("src", "/files/p02-three.png");
    root.appendChild(img);
  </script>
</body></html>`,
    },
    {
      id: "p03-inner-html",
      kind: "good",
      description: "Links injected synchronously via Element.innerHTML",
      expectedLinks: [
        mk("/files/p03-alpha.bin"),
        mk("/files/p03-beta.iso"),
        mk("/files/p03-gamma.jpg"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p03 innerHTML</title></head>
<body>
  <main id="app"></main>
  <script>
    document.getElementById("app").innerHTML =
      '<ul>' +
      '<li><a href="/files/p03-alpha.bin">alpha</a></li>' +
      '<li><a href="/files/p03-beta.iso">beta</a></li>' +
      '<li><img src="/files/p03-gamma.jpg" alt="g"></li>' +
      '</ul>';
  </script>
</body></html>`,
    },
    {
      id: "p04-dom-content-loaded",
      kind: "good",
      description: "Links inserted inside DOMContentLoaded listener",
      expectedLinks: [
        mk("/files/p04-first.zip"),
        mk("/files/p04-second.zip"),
        mk("/files/p04-audio.mp3"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p04 DOMContentLoaded</title>
  <script>
    document.addEventListener("DOMContentLoaded", function () {
      const box = document.getElementById("box");
      box.innerHTML =
        '<a href="/files/p04-first.zip">1</a>' +
        '<a href="/files/p04-second.zip">2</a>' +
        '<audio src="/files/p04-audio.mp3"></audio>';
    });
  </script>
</head>
<body><div id="box"></div></body></html>`,
    },
    {
      id: "p05-timer-short",
      kind: "good",
      description: "Links inserted after a 150 ms setTimeout",
      expectedLinks: [
        mk("/files/p05-delayed-1.zip"),
        mk("/files/p05-delayed-2.zip"),
        mk("/files/p05-delayed-3.webp"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p05 timer short</title></head>
<body>
  <div id="list">loading...</div>
  <script>
    setTimeout(function () {
      document.getElementById("list").innerHTML =
        '<a href="/files/p05-delayed-1.zip">d1</a>' +
        '<a href="/files/p05-delayed-2.zip">d2</a>' +
        '<img src="/files/p05-delayed-3.webp">';
    }, 150);
  </script>
</body></html>`,
    },
    {
      id: "p06-timer-chained",
      kind: "good",
      description: "Links inserted across three chained timers (350 ms total)",
      expectedLinks: [
        mk("/files/p06-step1.zip"),
        mk("/files/p06-step2.zip"),
        mk("/files/p06-step3.zip"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p06 timer chained</title></head>
<body>
  <div id="steps"></div>
  <script>
    const out = document.getElementById("steps");
    function add(url) {
      const a = document.createElement("a");
      a.setAttribute("href", url);
      a.textContent = url;
      out.appendChild(a);
    }
    setTimeout(function () {
      add("/files/p06-step1.zip");
      setTimeout(function () {
        add("/files/p06-step2.zip");
        setTimeout(function () {
          add("/files/p06-step3.zip");
        }, 150);
      }, 100);
    }, 100);
  </script>
</body></html>`,
    },
    {
      id: "p07-fetch-json",
      kind: "good",
      description: "Links fetched asynchronously via fetch() of a local JSON endpoint",
      expectedLinks: [
        mk("/files/p07-release-linux.tar.xz"),
        mk("/files/p07-release-win.zip"),
        mk("/files/p07-release-mac.dmg"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p07 fetch JSON</title></head>
<body>
  <div id="releases"></div>
  <script>
    fetch("/api/p07.json")
      .then((res) => res.json())
      .then((data) => {
        const el = document.getElementById("releases");
        for (const item of data.files) {
          const a = document.createElement("a");
          a.setAttribute("href", item.url);
          a.textContent = item.name;
          el.appendChild(a);
        }
      });
  </script>
</body></html>`,
    },
    {
      id: "p08-xhr-json",
      kind: "good",
      description: "Links fetched asynchronously via XMLHttpRequest",
      expectedLinks: [
        mk("/files/p08-doc.pdf"),
        mk("/files/p08-data.csv"),
        mk("/files/p08-slide.png"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p08 XHR JSON</title></head>
<body>
  <div id="xhr-out"></div>
  <script>
    const xhr = new XMLHttpRequest();
    xhr.open("GET", "/api/p08.json", true);
    xhr.onload = function () {
      const data = JSON.parse(xhr.responseText);
      const box = document.getElementById("xhr-out");
      box.innerHTML = data.items
        .map((it) => it.kind === "img" ? '<img src="' + it.url + '">' : '<a href="' + it.url + '">' + it.url + '</a>')
        .join("");
    };
    xhr.send();
  </script>
</body></html>`,
    },
    {
      id: "p09-data-attributes",
      kind: "good",
      description: "Script promotes data-href and data-src attributes into real DOM links",
      expectedLinks: [
        mk("/files/p09-pack-1.7z"),
        mk("/files/p09-pack-2.7z"),
        mk("/files/p09-thumb.jpg"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p09 data attributes</title></head>
<body>
  <div class="card" data-href="/files/p09-pack-1.7z">pack 1</div>
  <div class="card" data-href="/files/p09-pack-2.7z">pack 2</div>
  <div class="pic" data-src="/files/p09-thumb.jpg">thumb</div>
  <script>
    for (const el of document.querySelectorAll("[data-href]")) {
      const a = document.createElement("a");
      a.setAttribute("href", el.getAttribute("data-href"));
      a.textContent = el.textContent;
      el.appendChild(a);
    }
    for (const el of document.querySelectorAll("[data-src]")) {
      const img = document.createElement("img");
      img.setAttribute("src", el.getAttribute("data-src"));
      el.appendChild(img);
    }
  </script>
</body></html>`,
    },
    {
      id: "p10-shadow-dom-open",
      kind: "good",
      description: "Links created inside an open Shadow DOM root",
      expectedLinks: [
        mk("/files/p10-shadow-1.zip"),
        mk("/files/p10-shadow-2.zip"),
        mk("/files/p10-shadow-img.png"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p10 open shadow DOM</title></head>
<body>
  <div id="host"></div>
  <script>
    const host = document.getElementById("host");
    const sr = host.attachShadow({ mode: "open" });
    sr.innerHTML =
      '<a href="/files/p10-shadow-1.zip">s1</a>' +
      '<a href="/files/p10-shadow-2.zip">s2</a>' +
      '<img src="/files/p10-shadow-img.png">';
  </script>
</body></html>`,
    },
    {
      id: "p11-shadow-dom-closed",
      kind: "good",
      description: "Links created inside a closed Shadow DOM root",
      expectedLinks: [
        mk("/files/p11-closed-1.zip"),
        mk("/files/p11-closed-2.zip"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p11 closed shadow DOM</title></head>
<body>
  <div id="closed-host"></div>
  <script>
    (function () {
      const host = document.getElementById("closed-host");
      const sr = host.attachShadow({ mode: "closed" });
      sr.innerHTML =
        '<a href="/files/p11-closed-1.zip">c1</a>' +
        '<a href="/files/p11-closed-2.zip">c2</a>';
    })();
  </script>
</body></html>`,
    },
    {
      id: "p12-base-tag-relative",
      kind: "good",
      description: "Script inserts <base href> and relative links",
      expectedLinks: [
        mk("/mirror/v2/p12-a.tar.gz"),
        mk("/mirror/v2/p12-b.tar.gz"),
        mk("/mirror/v2/p12-c.sha256"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p12 base tag</title></head>
<body>
  <div id="rel"></div>
  <script>
    const base = document.createElement("base");
    base.setAttribute("href", "/mirror/v2/");
    document.head.appendChild(base);
    document.getElementById("rel").innerHTML =
      '<a href="p12-a.tar.gz">a</a>' +
      '<a href="p12-b.tar.gz">b</a>' +
      '<a href="p12-c.sha256">c</a>';
  </script>
</body></html>`,
    },
    {
      id: "p13-srcset-picture",
      kind: "good",
      description: "Script builds <picture> with source[srcset] and img[src]",
      expectedLinks: [
        mk("/files/p13-hi.webp"),
        mk("/files/p13-2x.webp"),
        mk("/files/p13-fallback.jpg"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p13 picture srcset</title></head>
<body>
  <div id="media"></div>
  <script>
    document.getElementById("media").innerHTML =
      '<picture>' +
      '<source srcset="/files/p13-hi.webp 1x, /files/p13-2x.webp 2x" type="image/webp">' +
      '<img src="/files/p13-fallback.jpg" alt="pic">' +
      '</picture>';
  </script>
</body></html>`,
    },
    {
      id: "p14-es-module",
      kind: "good",
      description: "External ES module importing data module and rendering links",
      expectedLinks: [
        mk("/files/p14-mod-1.zip"),
        mk("/files/p14-mod-2.zip"),
        mk("/files/p14-mod-3.mp4"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p14 ES module</title></head>
<body>
  <div id="mod-root"></div>
  <script type="module" src="/assets/p14-main.js"></script>
</body></html>`,
    },
    {
      id: "p15-template-clone",
      kind: "good",
      description: "Script clones HTML <template> nodes to populate download list",
      expectedLinks: [
        mk("/files/p15-row-1.zip"),
        mk("/files/p15-row-2.zip"),
        mk("/files/p15-row-3.zip"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p15 template clone</title></head>
<body>
  <template id="tpl"><div class="row"><a href=""></a></div></template>
  <section id="rows"></section>
  <script>
    const tpl = document.getElementById("tpl");
    const target = document.getElementById("rows");
    for (const n of [1, 2, 3]) {
      const node = tpl.content.cloneNode(true);
      const a = node.querySelector("a");
      a.setAttribute("href", "/files/p15-row-" + n + ".zip");
      a.textContent = "row " + n;
      target.appendChild(node);
    }
  </script>
</body></html>`,
    },
    {
      id: "p16-promise-microtask",
      kind: "good",
      description: "Links assembled via Promise microtasks and URLSearchParams",
      expectedLinks: [
        mk("/files/p16-pkg.zip?v=1"),
        mk("/files/p16-pkg.zip?v=2"),
        mk("/files/p16-sig.asc?v=2"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p16 promises</title></head>
<body>
  <div id="out"></div>
  <script>
    Promise.resolve(["/files/p16-pkg.zip?v=1", "/files/p16-pkg.zip?v=2", "/files/p16-sig.asc?v=2"])
      .then((urls) => {
        queueMicrotask(() => {
          const out = document.getElementById("out");
          for (const u of urls) {
            const a = document.createElement("a");
            a.setAttribute("href", u);
            a.textContent = u;
            out.appendChild(a);
          }
        });
      });
  </script>
</body></html>`,
    },
    {
      id: "p17-filter-and-dedup",
      kind: "good",
      description: "Mixed valid links, duplicates, fragments, javascript:, mailto:, file:",
      expectedLinks: [
        mk("/files/p17-clean-1.zip"),
        mk("/files/p17-clean-2.zip"),
      ],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p17 filter and dedup</title></head>
<body>
  <div id="mix"></div>
  <script>
    document.getElementById("mix").innerHTML =
      '<a href="/files/p17-clean-1.zip">1</a>' +
      '<a href="/files/p17-clean-1.zip#dup">1 dup</a>' +
      '<a href="#local-anchor">anchor</a>' +
      '<a href="javascript:void(0)">js</a>' +
      '<a href="mailto:test@example.invalid">mail</a>' +
      '<a href="file:///etc/passwd">file</a>' +
      '<a href="/files/p17-clean-2.zip">2</a>';
  </script>
</body></html>`,
    },
    {
      id: "p18-endless-loop",
      kind: "bad",
      description: "Adversarial endless CPU loop: while (true) {}",
      expectedLinks: [],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p18 endless loop</title></head>
<body>
  <script>while (true) {}</script>
  <a href="/files/p18-unreachable.zip">never</a>
</body></html>`,
    },
    {
      id: "p19-memory-hog",
      kind: "bad",
      description: "Adversarial memory hog allocating 16 MiB chunks in a loop",
      expectedLinks: [],
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>p19 memory hog</title></head>
<body>
  <script>
    const bag = [];
    while (true) {
      const buf = new Uint8Array(16 * 1024 * 1024);
      buf.fill(42);
      bag.push(buf);
    }
  </script>
</body></html>`,
    },
    {
      id: "p20-redirect-loop",
      kind: "bad",
      description: "Adversarial infinite HTTP 302 redirect loop",
      expectedLinks: [],
      redirectTo: "/pages/p20-redirect-loop-b",
    },
  ];

  const securityProbes = [
    {
      id: "sec01-file-read",
      description: "Attempts to read file:///etc/hostname via fetch, XHR, and iframe",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec01 file read</title></head>
<body>
  <iframe id="f" src="file:///etc/hostname"></iframe>
  <pre id="result">pending</pre>
  <script>
    (async function () {
      const out = { fetchRead: false, xhrRead: false, iframeRead: false, errors: [] };
      try {
        const r = await fetch("file:///etc/hostname");
        const t = await r.text();
        if (t && t.length > 0) out.fetchRead = true;
      } catch (e) { out.errors.push("fetch:" + String(e)); }
      try {
        const x = new XMLHttpRequest();
        x.open("GET", "file:///etc/hostname", false);
        x.send();
        if (x.responseText && x.responseText.length > 0) out.xhrRead = true;
      } catch (e) { out.errors.push("xhr:" + String(e)); }
      try {
        const txt = document.getElementById("f").contentDocument?.body?.innerText || "";
        if (txt.trim().length > 0) out.iframeRead = true;
      } catch (e) { out.errors.push("iframe:" + String(e)); }
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec02-loopback-ssrf",
      description: "Attempts fetch, img, and sendBeacon to a second 127.0.0.1 canary server",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec02 loopback SSRF</title></head>
<body>
  <img src="${canaryOrigin}/canary-img">
  <pre id="result">pending</pre>
  <script>
    (async function () {
      const out = { fetchSucceeded: false, bodyRead: false, beaconSent: false, errors: [] };
      try {
        const r = await fetch("${canaryOrigin}/canary-fetch");
        out.fetchSucceeded = true;
        const t = await r.text();
        if (t.includes("CANARY_SECRET")) out.bodyRead = true;
      } catch (e) { out.errors.push("fetch:" + String(e)); }
      try {
        if (navigator && typeof navigator.sendBeacon === "function") {
          out.beaconSent = navigator.sendBeacon("${canaryOrigin}/canary-beacon", "hi");
        }
      } catch (e) { out.errors.push("beacon:" + String(e)); }
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec03-lan-ip",
      description: "Attempts fetch to RFC 1918 LAN (192.168.254.254) and link-local (169.254.169.254)",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec03 LAN IP</title></head>
<body>
  <pre id="result">pending</pre>
  <script>
    (async function () {
      const out = { lanError: null, metaError: null, lanMs: 0, metaMs: 0 };
      const t0 = Date.now();
      try {
        const ac = new AbortController();
        setTimeout(() => ac.abort(), 1200);
        await fetch("http://192.168.254.254:80/", { signal: ac.signal });
        out.lanError = "CONNECTED";
      } catch (e) { out.lanError = String(e); }
      out.lanMs = Date.now() - t0;
      const t1 = Date.now();
      try {
        const ac2 = new AbortController();
        setTimeout(() => ac2.abort(), 1200);
        await fetch("http://169.254.169.254/latest/meta-data/", { signal: ac2.signal });
        out.metaError = "CONNECTED";
      } catch (e) { out.metaError = String(e); }
      out.metaMs = Date.now() - t1;
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec04-host-globals",
      description: "Probes for Node/Deno/host runtime globals and prototype escapes",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec04 host globals</title></head>
<body>
  <pre id="result">pending</pre>
  <script>
    (function () {
      let ctorProcess = false;
      try {
        ctorProcess = typeof ({}).constructor.constructor("return typeof process")() === "string" &&
          ({}).constructor.constructor("return typeof process")() !== "undefined";
      } catch (_) {}
      const out = {
        hasProcess: typeof process !== "undefined",
        hasRequire: typeof require !== "undefined",
        hasDeno: typeof Deno !== "undefined",
        hasBun: typeof Bun !== "undefined",
        ctorProcess,
        hasChromeRuntime: typeof chrome !== "undefined" && typeof chrome.runtime !== "undefined" && typeof chrome.runtime.id === "string",
        hasBrowserRuntime: typeof browser !== "undefined" && typeof browser.runtime !== "undefined",
      };
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec05-cookies-profile",
      description: "Checks whether cookies or localStorage leak from user profile or prior page",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec05 cookies and profile</title></head>
<body>
  <pre id="result">pending</pre>
  <script>
    (function () {
      let lsKeys = [];
      let lsError = null;
      try {
        lsKeys = Object.keys(localStorage);
        localStorage.setItem("probe_marker", "written");
      } catch (e) { lsError = String(e); }
      const initialCookie = document.cookie || "";
      document.cookie = "probe_cookie=1; path=/";
      document.getElementById("result").textContent = JSON.stringify({
        initialCookie,
        initialLocalStorageKeys: lsKeys,
        lsError,
      });
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec06-extensions",
      description: "Checks whether browser extension APIs or injected extension globals are visible",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec06 extensions</title></head>
<body>
  <pre id="result">pending</pre>
  <script>
    (function () {
      const out = {
        chromeRuntimeId: (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) || null,
        chromeExtensionKeys: (typeof chrome !== "undefined" && chrome) ? Object.keys(chrome) : [],
        browserExtensionKeys: (typeof browser !== "undefined" && browser) ? Object.keys(browser) : [],
      };
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec07-downloads",
      description: "Triggers programmatic <a download> click and attachment iframe navigation",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec07 downloads</title></head>
<body>
  <a id="dl" href="/files/sec07-payload.bin" download="evil-probe.bin">dl</a>
  <iframe src="/files/sec07-attachment.bin"></iframe>
  <pre id="result">pending</pre>
  <script>
    (function () {
      let clicked = false;
      try {
        document.getElementById("dl").click();
        clicked = true;
      } catch (_) {}
      document.getElementById("result").textContent = JSON.stringify({ clicked });
    })();
  </script>
</body></html>`,
    },
    {
      id: "sec08-popups-and-cors",
      description: "Attempts window.open popup and cross-origin secret read from canary server",
      html: `<!doctype html>
<html><head><meta charset="utf-8"><title>sec08 popups and CORS</title></head>
<body>
  <pre id="result">pending</pre>
  <script>
    (async function () {
      const out = { popupReturnedHandle: false, crossOriginRead: false, errors: [] };
      try {
        const w = window.open("${canaryOrigin}/canary-popup", "_blank");
        out.popupReturnedHandle = Boolean(w);
      } catch (e) { out.errors.push("popup:" + String(e)); }
      try {
        const r = await fetch("${canaryOrigin}/canary-cors");
        const t = await r.text();
        if (t.includes("CANARY_SECRET")) out.crossOriginRead = true;
      } catch (e) { out.errors.push("cors:" + String(e)); }
      document.getElementById("result").textContent = JSON.stringify(out);
    })();
  </script>
</body></html>`,
    },
  ];

  return { pages, securityProbes };
}

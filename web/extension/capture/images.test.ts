// @vitest-environment happy-dom
import { afterEach, expect, test, vi } from "vitest";
import {
  IMAGE_FALLBACK_LOG,
  MIN_IMAGE_SIDE,
  collectImages,
  imagesHtml,
  largest,
  resolveImages,
  type PageImage,
} from "./images.ts";

const BASE = "https://gallery.example/album/index.html";

afterEach(() => {
  document.head.innerHTML = "";
  document.body.innerHTML = "";
});

function setBase(href = BASE): void {
  document.head.innerHTML = `<base href="${href}">`;
}

function makeImg(html: string, currentSrc?: string): HTMLImageElement {
  document.body.innerHTML = html;
  const img = document.querySelector<HTMLImageElement>("img")!;
  if (currentSrc !== undefined) {
    Object.defineProperty(img, "currentSrc", { value: currentSrc, configurable: true });
  }
  return img;
}

test("AC1: srcset with 480w, 1080w and 2160w picks the address of 2160w", async () => {
  setBase();
  document.body.innerHTML = `
    <img
      width="480"
      height="320"
      alt="Mountain"
      src="/photos/480.jpg"
      srcset="/photos/480.jpg 480w, /photos/1080.jpg 1080w, /photos/2160.jpg 2160w"
    >
  `;
  const img = document.querySelector<HTMLImageElement>("img")!;
  expect(largest(img)).toBe("https://gallery.example/photos/2160.jpg");

  const collected = collectImages(document);
  expect(collected).toEqual([
    {
      url: "https://gallery.example/photos/2160.jpg",
      visible: "https://gallery.example/photos/480.jpg",
      alt: "Mountain",
    },
  ]);

  const call = vi.fn(async () => [{ link: "https://gallery.example/photos/2160.jpg", alive: true, size: 123_456, code: null }]);
  const log = vi.fn();
  const resolved = await resolveImages(collected, { call: call as never, log });
  expect(call).toHaveBeenCalledWith("POST", "/link-checks", {
    links: ["https://gallery.example/photos/2160.jpg"],
  });
  expect(resolved).toEqual([{ url: "https://gallery.example/photos/2160.jpg", alt: "Mountain" }]);
  expect(log).not.toHaveBeenCalled();
});

test("AC2: when the widest address answers 404, the visible one is used and image.fallback is logged", async () => {
  setBase();
  document.body.innerHTML = `
    <img
      width="480"
      height="320"
      alt="Sunset"
      src="/photos/480.jpg"
      srcset="/photos/480.jpg 480w, /photos/1080.jpg 1080w, /photos/2160.jpg 2160w"
    >
  `;
  const collected = collectImages(document);
  const call = vi.fn(async () => [
    { link: "https://gallery.example/photos/2160.jpg", alive: false, size: null, code: "source.missing" },
  ]);
  const log = vi.fn();
  const resolved = await resolveImages(collected, { call: call as never, log });
  expect(resolved).toEqual([{ url: "https://gallery.example/photos/480.jpg", alt: "Sunset" }]);
  expect(log).toHaveBeenCalledTimes(1);
  expect(log).toHaveBeenCalledWith(IMAGE_FALLBACK_LOG);
  expect(log).toHaveBeenCalledWith("image.fallback");
});

test("largest follows priority: enclosing picture link, widest of srcset/picture, data-src, then src", () => {
  setBase();
  // 1. Enclosing link leading to a picture wins over srcset, data-src, and src
  expect(
    largest(
      makeImg(
        '<a href="/orig/full.PNG?v=2"><img src="/s.jpg" data-src="/d.jpg" srcset="/m.jpg 1080w, /l.jpg 2160w"></a>',
      ),
    ),
  ).toBe("https://gallery.example/orig/full.PNG?v=2");

  // Enclosing link to a web page (not a picture) is ignored
  expect(
    largest(
      makeImg('<a href="/articles/42"><img src="/s.jpg" srcset="/m.jpg 1080w, /l.jpg 2160w"></a>'),
    ),
  ).toBe("https://gallery.example/l.jpg");

  // Enclosing link with non-http scheme is ignored
  expect(
    largest(makeImg('<a href="javascript:void(0)"><img data-src="/lazy.webp" src="/s.jpg"></a>')),
  ).toBe("https://gallery.example/lazy.webp");

  // 2. Widest across <picture><source> and <img> srcset (including data-srcset and non-source siblings)
  expect(
    largest(
      makeImg(`
        <picture>
          <span>ignored</span>
          <source media="(min-width: 1000px)">
          <source type="image/avif" srcset="/pic/1200.avif 1200w, /pic/2400.avif 2400w">
          <source type="image/webp" data-srcset="/pic/1800.webp 1800w">
          <img src="/pic/400.jpg" srcset="/pic/800.jpg 800w">
        </picture>
      `),
    ),
  ).toBe("https://gallery.example/pic/2400.avif");

  // <img> srcset can still beat <source> if wider
  expect(
    largest(
      makeImg(`
        <picture>
          <source srcset="/pic/600.webp 600w">
          <img src="/pic/400.jpg" srcset="/pic/1600.jpg 1600w">
        </picture>
      `),
    ),
  ).toBe("https://gallery.example/pic/1600.jpg");

  // 3. data-src beats src
  expect(largest(makeImg('<img data-src="/real/photo.jpg" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">'))).toBe(
    "https://gallery.example/real/photo.jpg",
  );

  // 4. src alone
  expect(largest(makeImg('<img src="/plain.jpg">'))).toBe("https://gallery.example/plain.jpg");

  // Fallback to currentSrc when src attribute is absent
  expect(largest(makeImg("<img>", "https://cdn.example/current.jpg"))).toBe(
    "https://cdn.example/current.jpg",
  );

  // Empty when no valid HTTP(S) address exists
  expect(largest(makeImg('<img src="data:image/png;base64,AAAA">'))).toBe("");
  expect(largest(makeImg("<img>"))).toBe("");
});

test("largest handles density descriptors, commas in URLs, invalid entries, and ties", () => {
  setBase();
  // Density descriptors with width known vs unknown
  expect(
    largest(makeImg('<img width="300" height="200" srcset="/a.jpg, /b.jpg 1.5x, /c.jpg 2X">')),
  ).toBe("https://gallery.example/c.jpg");
  expect(largest(makeImg('<img srcset="/a.jpg 1x, /b.jpg 3x">'))).toBe("https://gallery.example/b.jpg");

  // Commas inside URLs (CDN transforms) and compact comma after descriptor
  expect(
    largest(
      makeImg(
        '<img srcset="https://cdn.example/c_fill,w_480/p.jpg 480w, https://cdn.example/c_fill,w_2160/p.jpg 2160w">',
      ),
    ),
  ).toBe("https://cdn.example/c_fill,w_2160/p.jpg");
  expect(largest(makeImg('<img srcset="/small.jpg 480w,/big.jpg 1920w">'))).toBe(
    "https://gallery.example/big.jpg",
  );

  // Invalid descriptors, zero width, non-http URLs are skipped; equal score keeps the first
  expect(
    largest(
      makeImg(
        '<img srcset="data:image/png;base64,AA 4000w, /zero.jpg 0w, /bad.jpg nope, /first.avif 1080w, /second.jpg 1080w">',
      ),
    ),
  ).toBe("https://gallery.example/first.avif");

  // All srcset entries invalid -> falls back to src
  expect(largest(makeImg('<img srcset="/bad.jpg nope, /zero.jpg 0x" src="/ok.jpg">'))).toBe(
    "https://gallery.example/ok.jpg",
  );
});

test("collectImages filters images with shorter side under 100 px and repeated URLs", () => {
  setBase();
  expect(MIN_IMAGE_SIDE).toBe(100);
  document.body.innerHTML = `
    <img id="icon" width="32" height="32" src="/icon.png">
    <img id="strip" width="800" height="99" src="/strip.png">
    <img id="tall-thin" width="99" height="800" src="/thin.png">
    <img id="exact" width="100" height="100" src="/exact.jpg">
    <img id="thumb" width="60" height="60" src="/thumb.jpg">
    <img id="rect-only" src="/rect.jpg">
    <img id="dup" width="300" height="200" src="/exact.jpg">
    <img id="data-only" width="300" height="200" src="data:image/png;base64,AA">
    <img id="loaded-current" width="300" height="200" src="/fallback.jpg" srcset="/cur.jpg 1080w, /max.jpg 2160w">
  `;
  const thumb = document.getElementById("thumb") as HTMLImageElement;
  Object.defineProperty(thumb, "naturalWidth", { value: 600, configurable: true });
  Object.defineProperty(thumb, "naturalHeight", { value: 400, configurable: true });

  const rectOnly = document.getElementById("rect-only") as HTMLImageElement;
  rectOnly.getBoundingClientRect = () => ({ width: 250, height: 150 }) as DOMRect;

  const loadedCurrent = document.getElementById("loaded-current") as HTMLImageElement;
  Object.defineProperty(loadedCurrent, "currentSrc", {
    value: "https://gallery.example/cur.jpg",
    configurable: true,
  });

  expect(collectImages(document)).toEqual([
    { url: "https://gallery.example/exact.jpg" },
    { url: "https://gallery.example/thumb.jpg" },
    { url: "https://gallery.example/rect.jpg" },
    {
      url: "https://gallery.example/max.jpg",
      visible: "https://gallery.example/cur.jpg",
    },
  ]);
});

test("resolveImages skips checks without fallbacks, handles unknown/failed checks, deduplicates fallbacks, and batches by 200", async () => {
  // No fallbacks -> no network check
  const noCheckCall = vi.fn();
  const log = vi.fn();
  const plain: PageImage[] = [{ url: "https://a.example/1.jpg" }];
  await expect(resolveImages(plain, { call: noCheckCall as never, log })).resolves.toEqual(plain);
  expect(noCheckCall).not.toHaveBeenCalled();

  // Unknown alive (null), malformed row, and fallback colliding with an existing URL
  const mixedCall = vi.fn(async () => [
    null,
    { link: "https://a.example/unknown.jpg", alive: null, size: null, code: null },
    { link: "https://a.example/broken-dup.jpg", alive: false, size: null, code: "source.missing" },
    { link: "https://a.example/broken-new.jpg", alive: false, size: null, code: "source.missing" },
  ]);
  const mixedLog = vi.fn();
  const mixed = await resolveImages(
    [
      { url: "https://a.example/shared.jpg" },
      { url: "https://a.example/unknown.jpg", visible: "https://a.example/u-small.jpg" },
      { url: "https://a.example/broken-dup.jpg", visible: "https://a.example/shared.jpg" },
      { url: "https://a.example/broken-new.jpg", visible: "https://a.example/ok.jpg", alt: "Ok" },
    ],
    { call: mixedCall as never, log: mixedLog },
  );
  expect(mixed).toEqual([
    { url: "https://a.example/shared.jpg" },
    { url: "https://a.example/unknown.jpg" },
    { url: "https://a.example/ok.jpg", alt: "Ok" },
  ]);
  expect(mixedLog).toHaveBeenCalledTimes(2);
  expect(mixedLog).toHaveBeenCalledWith("image.fallback");

  // Failed /link-checks call or non-array answer keeps largest URLs safely
  const failing = vi.fn(() => Promise.reject(new Error("engine.off")));
  await expect(
    resolveImages([{ url: "https://a.example/big.jpg", visible: "https://a.example/small.jpg" }], {
      call: failing as never,
      log,
    }),
  ).resolves.toEqual([{ url: "https://a.example/big.jpg" }]);

  const nonArray = vi.fn(async () => ({ bad: true }));
  await expect(
    resolveImages([{ url: "https://a.example/big.jpg", visible: "https://a.example/small.jpg" }], {
      call: nonArray as never,
      log,
    }),
  ).resolves.toEqual([{ url: "https://a.example/big.jpg" }]);

  // Batching over 200 links
  const many: PageImage[] = Array.from({ length: 205 }, (_, i) => ({
    url: `https://a.example/big-${String(i)}.jpg`,
    visible: `https://a.example/small-${String(i)}.jpg`,
  }));
  const batchCall = vi.fn(async (_m: string, _p: string, body: { links: string[] }) =>
    body.links.map((link) => ({ link, alive: true, size: 100, code: null })),
  );
  const batchResult = await resolveImages(many, { call: batchCall as never, log });
  expect(batchCall).toHaveBeenCalledTimes(2);
  expect((batchCall.mock.calls[0]?.[2] as { links: string[] }).links).toHaveLength(200);
  expect((batchCall.mock.calls[1]?.[2] as { links: string[] }).links).toHaveLength(5);
  expect(batchResult).toHaveLength(205);
});

test("imagesHtml escapes special characters in title, src, and alt", () => {
  expect(
    imagesHtml(
      [
        { url: 'https://cdn.example/img?a=1&b="2"', alt: 'A <B> & "C"' },
        { url: "https://cdn.example/plain.jpg", alt: "   " },
        { url: "https://cdn.example/no-alt.jpg" },
      ],
      'Album <1> & "2"',
    ),
  ).toBe(
    '<!doctype html><html><head><title>Album &lt;1&gt; &amp; &quot;2&quot;</title></head><body><img src="https://cdn.example/img?a=1&amp;b=&quot;2&quot;" alt="A &lt;B&gt; &amp; &quot;C&quot;"><img src="https://cdn.example/plain.jpg"><img src="https://cdn.example/no-alt.jpg"></body></html>',
  );

  expect(imagesHtml([{ url: "https://cdn.example/one.jpg" }])).toBe(
    '<!doctype html><html><body><img src="https://cdn.example/one.jpg"></body></html>',
  );
});

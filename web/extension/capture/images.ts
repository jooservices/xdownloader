/** Minimum length of the shorter side in pixels for a page picture to be included. */
export const MIN_IMAGE_SIDE = 100;

/** Coded log entry emitted when the widest image address fails and the visible one is used. */
export const IMAGE_FALLBACK_LOG = "image.fallback";

const CHECK_BATCH = 200;
const IMAGE_EXTENSION = /\.(?:jpe?g|png|gif|webp|avif|bmp|svg|tiff?|ico|heic|heif|jxl)$/i;
const SRCSET_SPLIT = /(?<=\d[wx]),\s*|,\s+/i;
const DESCRIPTOR = /^(\d+(?:\.\d+)?)([wx])$/;

export interface PageImage {
  /** Largest candidate URL for this picture. */
  url: string;
  /** Visible URL on the page to fall back to when `url` fails (only when distinct from `url`). */
  visible?: string;
  /** Optional alt text for display name fallback. */
  alt?: string;
}

export interface ImageResolveTools {
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
  log(code: string): void;
}

interface Candidate {
  url: string;
  score: number;
}

function httpUrl(raw: string | null | undefined, base: string): string | undefined {
  const trimmed = raw?.trim() ?? "";
  if (trimmed.length === 0 || !URL.canParse(trimmed, base)) return undefined;
  const parsed = new URL(trimmed, base);
  return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : undefined;
}

function imageSize(img: HTMLImageElement): { width: number; height: number } {
  if (img.naturalWidth > 0 && img.naturalHeight > 0) {
    return { width: img.naturalWidth, height: img.naturalHeight };
  }
  if (img.width > 0 && img.height > 0) {
    return { width: img.width, height: img.height };
  }
  const rect = img.getBoundingClientRect();
  return { width: rect.width, height: rect.height };
}

function shorterSide(img: HTMLImageElement): number {
  const { width, height } = imageSize(img);
  return Math.min(width, height);
}

function referenceWidth(img: HTMLImageElement): number {
  const { width } = imageSize(img);
  return width > 0 ? width : 1;
}

function enclosingPictureLink(img: HTMLImageElement, base: string): string | undefined {
  const anchor = img.closest("a[href]");
  if (anchor === null) return undefined;
  const href = httpUrl(anchor.getAttribute("href"), base);
  if (href === undefined) return undefined;
  return IMAGE_EXTENSION.test(new URL(href).pathname) ? href : undefined;
}

function srcsetsOf(img: HTMLImageElement): string[] {
  const sets: string[] = [];
  const parent = img.parentElement;
  if (parent !== null && parent.tagName.toUpperCase() === "PICTURE") {
    for (const child of Array.from(parent.children)) {
      if (child.tagName.toUpperCase() !== "SOURCE") continue;
      const value = child.getAttribute("srcset") ?? child.getAttribute("data-srcset");
      if (value !== null) sets.push(value);
    }
  }
  for (const attr of ["srcset", "data-srcset"]) {
    const value = img.getAttribute(attr);
    if (value !== null) sets.push(value);
  }
  return sets;
}

function parseCandidate(entry: string, base: string, baseWidth: number): Candidate | undefined {
  const [rawUrl, descriptor] = entry.trim().split(/\s+/);
  const url = httpUrl(rawUrl, base);
  if (url === undefined) return undefined;
  if (descriptor === undefined) return { url, score: baseWidth };
  const lower = descriptor.toLowerCase();
  const match = DESCRIPTOR.exec(lower);
  if (match === null) return undefined;
  const amount = Number(match[1]);
  if (!(amount > 0)) return undefined;
  return { url, score: lower.endsWith("w") ? amount : amount * baseWidth };
}

function widestResponsive(img: HTMLImageElement, base: string): string | undefined {
  const baseWidth = referenceWidth(img);
  let best: Candidate | undefined;
  for (const set of srcsetsOf(img)) {
    for (const entry of set.split(SRCSET_SPLIT)) {
      const candidate = parseCandidate(entry, base, baseWidth);
      if (candidate !== undefined && (best === undefined || candidate.score > best.score)) {
        best = candidate;
      }
    }
  }
  return best?.url;
}

/**
 * Picks the largest picture address for `img`: the link around it when it leads to a picture,
 * the widest of `srcset` and `<picture>`, `data-src`, then `src`.
 */
export function largest(img: HTMLImageElement): string {
  const base = img.ownerDocument.baseURI;
  return (
    enclosingPictureLink(img, base) ??
    widestResponsive(img, base) ??
    httpUrl(img.getAttribute("data-src"), base) ??
    httpUrl(img.getAttribute("src"), base) ??
    httpUrl(img.currentSrc, base) ??
    ""
  );
}

function visibleUrl(img: HTMLImageElement, best: string, base: string): string | undefined {
  const current = img.currentSrc !== img.src ? httpUrl(img.currentSrc, base) : undefined;
  if (current !== undefined && current !== best) return current;
  const src = httpUrl(img.getAttribute("src"), base);
  return src !== undefined && src !== best ? src : undefined;
}

/**
 * Collects every picture on `doc` whose shorter side is at least 100 px, picking the largest
 * version of each and leaving out repeated addresses (in page order).
 */
export function collectImages(doc: Document): PageImage[] {
  const base = doc.baseURI;
  const seen = new Set<string>();
  const found: PageImage[] = [];
  for (const img of Array.from(doc.querySelectorAll<HTMLImageElement>("img"))) {
    if (shorterSide(img) < MIN_IMAGE_SIDE) continue;
    const url = largest(img);
    if (url.length === 0 || seen.has(url)) continue;
    seen.add(url);
    const visible = visibleUrl(img, url, base);
    const alt = img.alt.trim();
    found.push({
      url,
      ...(visible !== undefined ? { visible } : {}),
      ...(alt.length > 0 ? { alt } : {}),
    });
  }
  return found;
}

async function checkAlive(links: string[], call: ImageResolveTools["call"]): Promise<Map<string, boolean>> {
  const alive = new Map<string, boolean>();
  for (let start = 0; start < links.length; start += CHECK_BATCH) {
    const chunk = links.slice(start, start + CHECK_BATCH);
    const rows = await call<unknown>("POST", "/link-checks", { links: chunk }).catch(() => undefined);
    if (!Array.isArray(rows)) continue;
    for (const row of rows as Array<{ link?: unknown; alive?: unknown } | null>) {
      if (typeof row?.link === "string" && typeof row.alive === "boolean") {
        alive.set(row.link, row.alive);
      }
    }
  }
  return alive;
}

/**
 * Checks candidate largest addresses that have a distinct visible fallback via `POST /link-checks`.
 * When the widest address is broken (for example answers 404), falls back to the visible address,
 * logs `image.fallback`, and removes any duplicates introduced by the fallback.
 */
export async function resolveImages(images: readonly PageImage[], tools: ImageResolveTools): Promise<PageImage[]> {
  const toCheck = images
    .filter((image) => image.visible !== undefined && image.visible !== image.url)
    .map((image) => image.url);
  const alive = toCheck.length > 0 ? await checkAlive(toCheck, tools.call) : new Map<string, boolean>();
  const seen = new Set<string>();
  const resolved: PageImage[] = [];
  for (const image of images) {
    let url = image.url;
    if (image.visible !== undefined && image.visible !== image.url && alive.get(image.url) === false) {
      url = image.visible;
      tools.log(IMAGE_FALLBACK_LOG);
    }
    if (seen.has(url)) continue;
    seen.add(url);
    resolved.push(image.alt !== undefined ? { url, alt: image.alt } : { url });
  }
  return resolved;
}

function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

/** Builds minimal HTML holding only the chosen pictures so `POST /resolutions` lists them as images. */
export function imagesHtml(items: readonly Pick<PageImage, "url" | "alt">[], title = ""): string {
  const trimmedTitle = title.trim();
  const head = trimmedTitle.length > 0 ? `<head><title>${escapeHtml(trimmedTitle)}</title></head>` : "";
  const body = items
    .map((item) => {
      const alt = item.alt?.trim() ?? "";
      const altAttr = alt.length > 0 ? ` alt="${escapeHtml(alt)}"` : "";
      return `<img src="${escapeHtml(item.url)}"${altAttr}>`;
    })
    .join("");
  return `<!doctype html><html>${head}<body>${body}</body></html>`;
}

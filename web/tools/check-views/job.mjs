import { closeSync, existsSync, openSync, readSync } from 'node:fs';
import path from 'node:path';
import { JOB_ENV } from './config.mjs';

export { JOB_ENV };

const PICTURE_SIZES = new Map([
  [1440, 'desktop'],
  [390, 'phone'],
]);

export function sizeLabel([width, height]) {
  return `${width}x${height}`;
}

/** The picture of a view at one size, for example V13-desktop-dark.png; null where that size has none. */
export function pictureName(code, [width, , scheme]) {
  const size = PICTURE_SIZES.get(width);
  if (size === undefined) {
    return null;
  }
  return `${code}-${size}${scheme === 'dark' ? '-dark' : ''}.png`;
}

/** The width and height in pixels of a PNG file: two numbers after the signature and the name of the header chunk. */
function pngSize(file) {
  const bytes = Buffer.alloc(24);
  const handle = openSync(file, 'r');
  try {
    readSync(handle, bytes, 0, bytes.length, 0);
  } finally {
    closeSync(handle);
  }
  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
}

/** What a picture file says of itself, or null where the size has no picture or the file is missing. */
function pictureSize(pictures, code, config) {
  const name = pictureName(code, config);
  const file = name === null ? null : path.join(pictures, name);
  return file === null || !existsSync(file) ? null : pngSize(file);
}

/**
 * The scale a picture was drawn at: its width divided by the width of the viewport. A picture that
 * is missing, or whose width is no scale of 2, gets 1: the comparison then reports the size.
 */
export function pictureScale(pictures, code, config) {
  const size = pictureSize(pictures, code, config);
  return size !== null && size.width === config[0] * 2 ? 2 : 1;
}

/**
 * The height in css pixels that the picture was drawn with, so that a page that is as high as its
 * window (as the app is) is as high as the picture. The height of the size where there is no picture.
 */
export function pictureHeight(pictures, code, config) {
  const size = pictureSize(pictures, code, config);
  return size === null ? config[1] : Math.round(size.height / pictureScale(pictures, code, config));
}

/** The browser for a size at the scale of its picture. No motion, so a picture never shows a moment of an animation; the policy of the page may not stop the checks from running in it. */
export function contextOptions([width, height, colorScheme, locale], scale = 1) {
  return {
    viewport: { width, height },
    colorScheme,
    locale,
    reducedMotion: 'reduce',
    bypassCSP: true,
    deviceScaleFactor: scale,
  };
}

export function toPosix(file, separator = path.sep) {
  return file.split(separator).join('/');
}

/** The app with the sample data of the design file instead of the engine. */
export function appCommand(port) {
  return `npm run dev -w @xdownloader/app-web -- --mode sample --host 127.0.0.1 --port ${port} --strictPort`;
}

/** The preview of the extension (its popup and its page over a web page) with the sample data. */
export function extensionCommand(port) {
  return `npm run preview -w @xdownloader/extension -- --port ${port} --strictPort`;
}

export function readJob(env) {
  const text = env[JOB_ENV];
  if (text === undefined) {
    throw new Error(`${JOB_ENV} is not set: start the checks with node web/tools/check-views.mjs`);
  }
  return JSON.parse(text);
}

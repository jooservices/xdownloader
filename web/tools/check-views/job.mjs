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

/** No motion, so a picture never shows a moment of an animation; the policy of the page may not stop the checks from running in it. */
export function contextOptions([width, height, colorScheme, locale]) {
  return {
    viewport: { width, height },
    colorScheme,
    locale,
    reducedMotion: 'reduce',
    bypassCSP: true,
  };
}

export function toPosix(file, separator = path.sep) {
  return file.split(separator).join('/');
}

/** The app with the sample data of the design file instead of the engine (E4.7.7: npm run dev -- --sample). */
export function appCommand(port) {
  return `npm run dev -w @xdownloader/app-web -- --sample --host 127.0.0.1 --port ${port} --strictPort`;
}

export function readJob(env) {
  const text = env[JOB_ENV];
  if (text === undefined) {
    throw new Error(`${JOB_ENV} is not set: start the checks with node web/tools/check-views.mjs`);
  }
  return JSON.parse(text);
}

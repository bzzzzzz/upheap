/**
 * Where the API is: the origin root, whatever base path the app is built for. The server mounts the API there and
 * serves the app's assets as its fallback, so an API address never takes `BASE`, while a link to an app page does.
 * Every API address in the app is built from this, so mounting the API somewhere else changes this one line.
 */
export const API_ROOT = window.location.origin;

/** The address of an API path, such as `/api/v1/me`, for what can't go through the typed client (images, frames, links). */
export function apiUrl(path: `/api/${string}`): string {
  return `${API_ROOT}${path}`;
}

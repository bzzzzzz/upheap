/**
 * The app's base path without its trailing slash: empty unless the app is built for another base (Vite's `base`). For
 * links to app pages only: the API is at the origin root, so API addresses come from `apiUrl` and never take this.
 */
export const BASE = import.meta.env.BASE_URL.replace(/\/$/, "");

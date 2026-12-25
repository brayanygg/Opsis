/**
 * Builds cross-platform Tauri v2 custom URI scheme URLs for `img://` and `thumb://`.
 *
 * - Linux / macOS: `{scheme}://localhost/{imageId}`
 * - Windows (WebView2): `http://{scheme}.localhost/{imageId}`
 */
export function buildMediaUrl(
  scheme: "img" | "thumb",
  imageId: number,
  platform?: string,
  size?: "thumb" | "display"
): string {
  const isWindows =
    platform === "windows" ||
    (typeof navigator !== "undefined" &&
      /windows/i.test(navigator.userAgent));

  const query = scheme === "thumb" && size === "display" ? "?size=display" : "";

  if (isWindows) {
    return `http://${scheme}.localhost/${imageId}${query}`;
  }
  return `${scheme}://localhost/${imageId}${query}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  return `${value.toFixed(1)} ${units[idx]}`;
}

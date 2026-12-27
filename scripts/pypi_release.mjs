import path from "node:path";

export async function pypiReleaseComplete(version, wheel, source, request = fetch) {
  const response = await request("https://pypi.org/pypi/ltcai/" + encodeURIComponent(version) + "/json");
  if (response.status === 404) return false;
  if (!response.ok) throw new Error("PyPI lookup failed with HTTP " + response.status);

  const release = await response.json();
  if (!Array.isArray(release?.urls) || release.urls.some(file => typeof file?.filename !== "string")) {
    throw new Error("PyPI returned an invalid urls list");
  }
  const files = new Set(release.urls.map(file => file.filename));
  return files.has(path.basename(wheel)) && files.has(path.basename(source));
}

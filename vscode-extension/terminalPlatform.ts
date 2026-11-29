export function terminalPlatform(platform: NodeJS.Platform = process.platform): string {
  switch (platform) {
    case "win32": return "Windows (PowerShell)";
    case "darwin": return "macOS (zsh)";
    case "linux": return "Linux (POSIX shell)";
    default: return `${platform} (POSIX shell)`;
  }
}

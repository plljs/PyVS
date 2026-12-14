export function normalizeDisplayPath(path: string): string {
  const trimmed = path.trim();
  if (!trimmed) return trimmed;

  const msysDrive = trimmed.match(/^\/([a-zA-Z])\/(.+)$/);
  if (msysDrive) {
    return `${msysDrive[1].toUpperCase()}:/${msysDrive[2]}`;
  }

  const cygwinDrive = trimmed.match(/^\/cygdrive\/([a-zA-Z])\/(.+)$/);
  if (cygwinDrive) {
    return `${cygwinDrive[1].toUpperCase()}:/${cygwinDrive[2]}`;
  }

  return trimmed.replace(/^\\\\\?\\UNC\\/i, '\\\\').replace(/^\\\\\?\\(?=[a-z]:\\)/i, '');
}

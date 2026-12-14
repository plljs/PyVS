/** Images are displayed in an <img>, never inserted as SVG markup. */
export function safePluginIcon(value?: string): string | undefined {
  if (!value || value.length > 720_000) return undefined;
  if (/^data:image\/(?:png|jpeg|gif|webp|x-icon|svg\+xml);base64,[A-Za-z0-9+/]+={0,2}$/.test(value)) return value;
  try {
    const url = new URL(value, window.location.origin);
    if (url.username || url.password) return undefined;
    if (url.protocol === 'https:' || url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)) return url.toString();
  } catch { /* Fall back to the type icon. */ }
  return undefined;
}

export async function preparePluginIcon(file: File): Promise<string> {
  if (file.size > 2 * 1024 * 1024) throw new Error('plugins.icon.tooLarge');
  if (!['image/png', 'image/jpeg', 'image/webp', 'image/gif', 'image/svg+xml', 'image/x-icon', 'image/vnd.microsoft.icon'].includes(file.type)) throw new Error('plugins.icon.invalid');
  const objectUrl = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = objectUrl;
    try { await image.decode(); } catch { throw new Error('plugins.icon.invalid'); }
    const { naturalWidth: width, naturalHeight: height } = image;
    if (!width || !height || width > 8192 || height > 8192 || width * height > 32_000_000) throw new Error('plugins.icon.dimensions');
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 256;
    const context = canvas.getContext('2d');
    if (!context) throw new Error('plugins.icon.invalid');
    const scale = Math.min(256 / width, 256 / height);
    context.imageSmoothingQuality = 'high';
    context.drawImage(image, (256 - width * scale) / 2, (256 - height * scale) / 2, width * scale, height * scale);
    return canvas.toDataURL('image/png');
  } finally { URL.revokeObjectURL(objectUrl); }
}

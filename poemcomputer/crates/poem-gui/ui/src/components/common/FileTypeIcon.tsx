import { Atom, Braces, Code2, FileCode2, FileText, Hash, Settings2, Terminal } from 'lucide-react';

export function FileTypeIcon({ path, size = 18 }: { path: string; size?: number }) {
  const extension = path.split('.').pop()?.toLowerCase();
  const Icon = extension === 'tsx' || extension === 'jsx' ? Atom
    : extension === 'json' || extension === 'jsonc' ? Braces
    : extension === 'css' || extension === 'scss' ? Hash
    : extension === 'md' || extension === 'txt' ? FileText
    : extension === 'sh' || extension === 'ps1' ? Terminal
    : extension === 'toml' || extension === 'yaml' || extension === 'yml' ? Settings2
    : extension === 'html' || extension === 'xml' ? Code2 : FileCode2;
  return <Icon size={size} className={`review-file-icon review-file-icon-${extension || 'text'}`} aria-hidden="true" />;
}

import SyntaxHighlighter from 'react-syntax-highlighter/dist/esm/prism-async-light';

type CodeBlockProps = {
  code: string;
  language?: string;
  maxHeight?: string;
  compact?: boolean;
};

const EXTENSION_LANGUAGES: Record<string, string> = {
  js: 'javascript',
  jsx: 'jsx',
  ts: 'typescript',
  tsx: 'tsx',
  mjs: 'javascript',
  cjs: 'javascript',
  mts: 'typescript',
  cts: 'typescript',
  py: 'python',
  pyw: 'python',
  pyi: 'python',
  ipynb: 'json',
  rs: 'rust',
  go: 'go',
  zig: 'zig',
  nim: 'nim',
  nims: 'nim',
  d: 'd',
  di: 'd',
  adb: 'ada',
  ads: 'ada',
  ada: 'ada',
  v: 'v',
  cr: 'crystal',
  java: 'java',
  kt: 'kotlin',
  kts: 'kotlin',
  scala: 'scala',
  sc: 'scala',
  groovy: 'groovy',
  gradle: 'groovy',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  cxx: 'cpp',
  cc: 'cpp',
  hpp: 'cpp',
  hh: 'cpp',
  hxx: 'cpp',
  cs: 'csharp',
  fs: 'fsharp',
  fsx: 'fsharp',
  fsi: 'fsharp',
  vb: 'vbnet',
  php: 'php',
  phtml: 'php',
  rb: 'ruby',
  erb: 'erb',
  swift: 'swift',
  dart: 'dart',
  m: 'objectivec',
  mm: 'objectivec',
  elm: 'elm',
  hx: 'haxe',
  hxml: 'haxe',
  ex: 'elixir',
  exs: 'elixir',
  erl: 'erlang',
  hrl: 'erlang',
  clj: 'clojure',
  cljs: 'clojure',
  cljc: 'clojure',
  hs: 'haskell',
  lhs: 'haskell',
  ml: 'ocaml',
  mli: 'ocaml',
  re: 'reason',
  rei: 'reason',
  sh: 'bash',
  bash: 'bash',
  zsh: 'bash',
  fish: 'bash',
  ksh: 'bash',
  csh: 'bash',
  ps1: 'powershell',
  psm1: 'powershell',
  psd1: 'powershell',
  bat: 'batch',
  cmd: 'batch',
  tcl: 'tcl',
  awk: 'awk',
  lua: 'lua',
  vbs: 'vbscript',
  vbe: 'vbscript',
  wsf: 'markup',
  jse: 'javascript',
  r: 'r',
  R: 'r',
  jl: 'julia',
  matlab: 'matlab',
  sas: 'sas',
  f: 'fortran',
  for: 'fortran',
  f77: 'fortran',
  f90: 'fortran',
  f95: 'fortran',
  f03: 'fortran',
  f08: 'fortran',
  cob: 'cobol',
  cbl: 'cobol',
  cpy: 'cobol',
  sql: 'sql',
  pks: 'plsql',
  pkb: 'plsql',
  pls: 'plsql',
  tql: 'sql',
  graphql: 'graphql',
  gql: 'graphql',
  html: 'markup',
  htm: 'markup',
  xhtml: 'markup',
  xml: 'xml',
  svg: 'markup',
  css: 'css',
  scss: 'scss',
  sass: 'sass',
  less: 'less',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  toml: 'toml',
  ini: 'ini',
  conf: 'ini',
  env: 'bash',
  md: 'markdown',
  mdx: 'markdown',
  markdown: 'markdown',
  dockerfile: 'docker',
  dockerignore: 'docker',
  vue: 'vue',
  svelte: 'svelte',
  pl: 'perl',
  pm: 'perl',
  t: 'perl',
  lisp: 'lisp',
  lsp: 'lisp',
  cl: 'lisp',
  el: 'lisp',
  scm: 'scheme',
  ss: 'scheme',
  rkt: 'racket',
  pro: 'prolog',
  prolog: 'prolog',
  tex: 'latex',
  cls: 'latex',
  sty: 'latex',
  proto: 'protobuf',
  tf: 'hcl',
  tfvars: 'hcl',
  hcl: 'hcl',
  nginx: 'nginx',
  rego: 'rego',
  sol: 'solidity',
  asm: 'asm6502',
  nasm: 'nasm',
  sasm: 'nasm',
  s: 'asm6502',
  sv: 'verilog',
  svh: 'verilog',
  vh: 'verilog',
  vhd: 'vhdl',
  vhdl: 'vhdl',
  pde: 'processing',
  wasm: 'wasm',
  wat: 'wasm',
  diff: 'diff',
  patch: 'diff',
};

export function CodeBlock({ code, language, maxHeight = 'min(46vh, 520px)', compact = false }: CodeBlockProps) {
  const detectedLanguage = normalizeLanguage(language) || inferCodeLanguage(code);
  const displayLanguage = detectedLanguage || 'text';
  const languageLabel = languageDisplayName(displayLanguage);

  return (
    <div
      className="poem-code-block relative overflow-hidden rounded-md border"
      style={{ backgroundColor: 'var(--code-bg)' }}
    >
      {displayLanguage !== 'text' && (
        <div
          className="absolute right-2 top-2 z-10 rounded-sm px-1.5 py-0.5 text-[11px]"
          style={{
            backgroundColor: 'var(--color-bg-main)',
            color: 'var(--color-text-secondary)',
            border: '1px solid var(--code-border)',
          }}
        >
          {languageLabel}
        </div>
      )}
      <SyntaxHighlighter
        style={{}}
        language={displayLanguage}
        PreTag="div"
        wrapLongLines
        customStyle={{
          margin: 0,
          borderRadius: 0,
          fontSize: compact ? '11px' : '12px',
          lineHeight: compact ? '1.45' : '1.55',
          maxHeight,
          overflow: 'auto',
          padding: compact ? '8px 10px' : '12px',
          paddingTop: displayLanguage !== 'text' ? '28px' : undefined,
          background: 'var(--code-bg)',
          color: 'var(--code-fg)',
        }}
        codeTagProps={{
          style: {
            fontFamily: 'var(--font-mono)',
            color: 'var(--code-fg)',
          },
        }}
      >
        {code}
      </SyntaxHighlighter>
    </div>
  );
}

function languageDisplayName(language: string): string {
  const labels: Record<string, string> = {
    powershell: 'PowerShell',
    batch: 'CMD',
    bash: 'Shell',
    javascript: 'JavaScript',
    typescript: 'TypeScript',
    json: 'JSON',
    yaml: 'YAML',
    markup: 'HTML/XML',
    csharp: 'C#',
    fsharp: 'F#',
    c: 'C',
    cpp: 'C++',
    zig: 'Zig',
    nim: 'Nim',
    d: 'D',
    ada: 'Ada',
    v: 'V',
    crystal: 'Crystal',
    java: 'Java',
    kotlin: 'Kotlin',
    scala: 'Scala',
    groovy: 'Groovy',
    python: 'Python',
    ruby: 'Ruby',
    php: 'PHP',
    dart: 'Dart',
    swift: 'Swift',
    objectivec: 'Objective-C',
    elm: 'Elm',
    haxe: 'Haxe',
    perl: 'Perl',
    tcl: 'Tcl',
    awk: 'AWK',
    lua: 'Lua',
    vbscript: 'VBScript',
    vbnet: 'VB.NET',
    r: 'R',
    matlab: 'MATLAB',
    julia: 'Julia',
    sql: 'SQL',
    plsql: 'PL/SQL',
    sas: 'SAS',
    fortran: 'Fortran',
    cobol: 'COBOL',
    haskell: 'Haskell',
    erlang: 'Erlang',
    elixir: 'Elixir',
    ocaml: 'OCaml',
    lisp: 'Common Lisp',
    scheme: 'Scheme',
    racket: 'Racket',
    clojure: 'Clojure',
    prolog: 'Prolog',
    nasm: 'Assembly',
    asm6502: 'Assembly',
    verilog: 'Verilog',
    vhdl: 'VHDL',
    processing: 'Processing',
    solidity: 'Solidity',
    hcl: 'HCL',
  };
  return labels[language] || language;
}

export function inferCodeLanguage(code: string, hint?: string): string {
  const filename = hint?.trim().split(/[\\/]/).pop() || '';
  const extension = filename.match(/\.([a-zA-Z0-9]+)$/)?.[1]?.toLowerCase();
  const fileHint = Boolean(extension || (hint && /[\\/]/.test(hint)));
  const hinted = fileHint ? (extension && EXTENSION_LANGUAGES[extension]) || '' : normalizeLanguage(hint);
  if (hinted) return hinted;

  const trimmed = code.trim();
  const firstLine = trimmed.split(/\r?\n/, 1)[0] || '';
  const extensionMatch = trimmed.match(/(?:^|\s|['"`])[\w .:/\\-]+\.([a-zA-Z0-9]+)(?:['"`\s:]|$)/);
  if (extensionMatch) {
    const byExtension = EXTENSION_LANGUAGES[extensionMatch[1].toLowerCase()];
    if (byExtension) return byExtension;
  }

  if (/^#!.*\b(python|python3)\b/i.test(firstLine)) return 'python';
  if (/^#!.*\b(bash|sh|zsh|fish)\b/i.test(firstLine)) return 'bash';
  if (/^#!.*\b(node|deno|bun)\b/i.test(firstLine)) return 'javascript';
  if (/^#!.*\b(pwsh|powershell)\b/i.test(firstLine)) return 'powershell';
  if (/^#!.*\b(ruby)\b/i.test(firstLine)) return 'ruby';
  if (/^#!.*\b(perl)\b/i.test(firstLine)) return 'perl';
  if (/^#!.*\b(php)\b/i.test(firstLine)) return 'php';
  if (/^\s*python(?:3)?(?:\.exe)?\s+(-|-[\w-]+|\S)/i.test(trimmed) || /\bpython(?:3)?\s+-\s*<<['"]?PY/i.test(trimmed)) return 'python';
  if (isPowerShellSnippet(trimmed)) return 'powershell';
  if (isBatchSnippet(trimmed)) return 'batch';
  if (/^\s*(npm|pnpm|yarn|bun|node|deno|git|cargo|rustc|go|python|pip|uv|pytest|npx|make|cmake|gradle|mvn|docker|kubectl|helm|terraform)\b/m.test(trimmed)) return 'bash';
  if (/^\s*(SELECT|INSERT|UPDATE|DELETE|CREATE|ALTER|DROP)\b/i.test(trimmed)) return 'sql';
  if (/\b(PROCEDURE|FUNCTION|PACKAGE|BEGIN|END;|EXCEPTION)\b/i.test(trimmed) && /;\s*$/m.test(trimmed)) return 'plsql';
  if (/\bGO\s*$|\bDECLARE\s+@\w+|\bNVARCHAR\b|\bTOP\s*\(|\bCREATE\s+PROC(?:EDURE)?\b/im.test(trimmed)) return 'sql';
  if (/^\s*(query|mutation|subscription)\s+\w*\s*[{(]/i.test(trimmed)) return 'graphql';
  if (/^\s*[{[]/.test(trimmed)) return 'json';
  if (/^\s*</.test(trimmed)) return 'markup';
  if (/^\s*---(?:\r?\n|$)/.test(trimmed) || /^[\w.-]+:\s+.+$/m.test(trimmed)) return 'yaml';
  if (isBashSnippet(trimmed)) return 'bash';
  if (/\b(fn|let|mut|impl|trait|use)\b/.test(trimmed) && /::|->|=>/.test(trimmed)) return 'rust';
  if (/\bconst\s+\w+\s*=\s*@import\("std"\)|\bpub\s+fn\s+main\s*\(\)\s*!?void|\bdefer\b|\bcomptime\b/.test(trimmed)) return 'zig';
  if (/\bproc\s+\w+\s*\([^)]*\)\s*(?::|=)|\bimport\s+\w+|\becho\s+["']/.test(trimmed) && /\bvar\b|\blet\b|\bdiscard\b|\bseq\[/.test(trimmed)) return 'nim';
  if (/\bmodule\s+main\b|\bfn\s+main\s*\(\)|\bprintln\s*\(|\bmut\s+\w+\s*:=/.test(trimmed)) return 'v';
  if (/\bvoid\s+main\s*\(|\bimport\s+std\.|\bimmutable\b|\bstruct\s+\w+/.test(trimmed) && /;\s*$|{\s*$/m.test(trimmed)) return 'd';
  if (/\bwith\s+Ada\.|\bprocedure\s+\w+\s+is\b|\bbegin\b[\s\S]+\bend\s+\w+;/i.test(trimmed)) return 'ada';
  if (/\brequire\s+"[^"]+"|\bdef\s+\w+|\bclass\s+\w+|\bend\b/.test(trimmed) && /\bputs\b|\b@[A-Za-z_]/.test(trimmed)) return 'crystal';
  if (/\b(def|import|from|class|print)\b/.test(trimmed) && /:\s*(#.*)?(?:\r?\n|$)/.test(trimmed)) return 'python';
  if (/\bdef\s+\w+|\bclass\s+\w+|\bmodule\s+\w+|\bputs\b|\brequire\s+["']/.test(trimmed) && /\bend\b/.test(trimmed)) return 'ruby';
  if (/<\?php|\bnamespace\s+[\w\\]+;|\bfunction\s+\w+\s*\(|\$\w+\s*=/.test(trimmed) && /;\s*$|<\?php/m.test(trimmed)) return 'php';
  if (/\b(interface|type|namespace|implements|declare)\b/.test(trimmed)) return 'typescript';
  if (/\b(function|const|let|var|import|export|=>)\b/.test(trimmed)) return 'javascript';
  if (/\bvoid\s+main\s*\(\)|\bWidget\s+build\s*\(|\bclass\s+\w+\s+extends\s+StatelessWidget|\bimport\s+'package:/.test(trimmed)) return 'dart';
  if (/\bimport\s+SwiftUI\b|\bfunc\s+\w+\s*\(|\bvar\s+\w+\s*:|\blet\s+\w+\s*=|\bstruct\s+\w+\s*:\s*View/.test(trimmed)) return 'swift';
  if (/#import\s+<|\b@interface\b|\b@implementation\b|\b@end\b|\bNSLog\s*\(/.test(trimmed)) return 'objectivec';
  if (/\bmodule\s+\w+\s+exposing\b|\bimport\s+Html\b|\bmain\s*=/.test(trimmed)) return 'elm';
  if (/\bclass\s+\w+|\btypedef\s+\w+|\bpackage\s+[\w.]+;|\btrace\s*\(/.test(trimmed) && /;\s*$|{\s*$/m.test(trimmed)) return 'haxe';
  if (/\b(public|private|protected|class|interface|enum|package)\b/.test(trimmed) && /;\s*$|{\s*$/m.test(trimmed)) return 'java';
  if (/\bfun\s+\w+\s*\(|\bval\s+\w+\s*=|\bvar\s+\w+\s*=|\bdata\s+class\b|\bobject\s+\w+/.test(trimmed)) return 'kotlin';
  if (/\bobject\s+\w+|\bcase\s+class\b|\bdef\s+\w+\s*\(|\bval\s+\w+\s*=|\btrait\s+\w+/.test(trimmed)) return 'scala';
  if (/\bclass\s+\w+|\bdef\s+\w+\s*\(|\bprintln\s+|\bClosure\b/.test(trimmed) && /\bimport\s+groovy\.|->|@\w+/.test(trimmed)) return 'groovy';
  if (/\busing\s+System;|\bnamespace\s+\w+|\bConsole\.Write(Line)?\b/.test(trimmed)) return 'csharp';
  if (/\bopen\s+System\b|\blet\s+\w+\s*=|\btype\s+\w+\s*=|\bprintfn\b/.test(trimmed)) return 'fsharp';
  if (/\bfunc\s+\w+\s*\(|\bpackage\s+\w+/.test(trimmed)) return 'go';
  if (/\b#include\s*<|\bint\s+main\s*\(/.test(trimmed)) return 'cpp';
  if (/\b#include\s*<|\bstd::|\btemplate\s*<|\busing\s+namespace\s+std\b/.test(trimmed)) return 'cpp';
  if (/\b#include\s*<|\bint\s+main\s*\(|\bprintf\s*\(|\bscanf\s*\(/.test(trimmed)) return 'c';
  if (/\bprogram\s+\w+|\bsubroutine\s+\w+|\bimplicit\s+none\b|\bend\s+program\b/i.test(trimmed)) return 'fortran';
  if (/^\s{0,7}(IDENTIFICATION|ENVIRONMENT|DATA|PROCEDURE)\s+DIVISION\./im.test(trimmed)) return 'cobol';
  if (/\bdefmodule\b|\bIO\.puts\b/.test(trimmed)) return 'elixir';
  if (/\b-module\s*\(|\b-export\s*\(|\b[A-Za-z_]\w*\s*\([^)]*\)\s*->/.test(trimmed)) return 'erlang';
  if (/\blet\s+\w+\s*=|\btype\s+\w+\s*=|\bmodule\s+\w+|\bmatch\s+.+\s+with\b/.test(trimmed)) return 'ocaml';
  if (/\b(defun|defmacro|lambda)\b/.test(trimmed)) return 'clojure';
  if (/\b(ns\s+[\w.-]+|\(defn\s+|\(def\s+|\(let\s+\[)/.test(trimmed)) return 'clojure';
  if (/\(define\s+|\(lambda\s+|\(display\s+/.test(trimmed)) return 'scheme';
  if (/^#lang\s+racket|\(module\s+|\(require\s+/.test(trimmed)) return 'racket';
  if (/\(defun\s+|\(defmacro\s+|\(format\s+t\b|\(loop\s+/.test(trimmed)) return 'lisp';
  if (/\b[a-z][\w_]*\([^)]*\)\s*:-|\bconsult\s*\(|\bwrite\s*\(/.test(trimmed)) return 'prolog';
  if (/\bmodule\s+\w+\s+where\b|::\s*[A-Za-z0-9_[\]().,\s-]+/.test(trimmed)) return 'haskell';
  if (/\buse\s+strict;|\buse\s+warnings;|\bmy\s+\$\w+|\bsub\s+\w+/.test(trimmed)) return 'perl';
  if (/\bproc\s+\w+\s*\{|\bputs\s+|\bset\s+\w+|\bexpr\s+\{/.test(trimmed)) return 'tcl';
  if (/^\s*(BEGIN|END)\s*\{|\$[0-9]+\b|\bawk\s+['"]/.test(trimmed)) return 'awk';
  if (/\blocal\s+\w+|\bfunction\s+\w+\s*\(|\bprint\s*\(|\brequire\s*\(/.test(trimmed)) return 'lua';
  if (/\bOption\s+Explicit\b|\bDim\s+\w+|\bWScript\.Echo\b|\bSet\s+\w+\s*=/.test(trimmed)) return 'vbscript';
  if (/\bDim\s+\w+|\bSub\s+\w+\s*\(|\bEnd\s+Sub\b|\bConsole\.WriteLine\b/.test(trimmed)) return 'vbnet';
  if (/\bset\.seed\s*\(|\blibrary\s*\(|\bdata\.frame\s*\(|\b<-|\bggplot\s*\(/.test(trimmed)) return 'r';
  if (/\bfunction\s+\w+\s*=|\bend\b|\bdisp\s*\(|\bplot\s*\(|%[^\n]*/.test(trimmed) && /;\s*$|\bend\b/m.test(trimmed)) return 'matlab';
  if (/\busing\s+\w+|\bfunction\s+\w+\s*\(|\bprintln\s*\(|\bend\b/.test(trimmed)) return 'julia';
  if (/\bDATA\s+\w+;|\bPROC\s+\w+|RUN;\s*$/im.test(trimmed)) return 'sas';
  if (/\bpragma\s+solidity\b|\bcontract\s+\w+|\bfunction\s+\w+\s*\([^)]*\)\s+(public|external|internal|private)/.test(trimmed)) return 'solidity';
  if (/\bmodule\s+\w+\s*\(|\balways\s*@|\bassign\s+\w+|\bendmodule\b/.test(trimmed)) return 'verilog';
  if (/\blibrary\s+IEEE;|\bentity\s+\w+\s+is\b|\barchitecture\s+\w+\s+of\b|\bend\s+architecture\b/i.test(trimmed)) return 'vhdl';
  if (/\bvoid\s+setup\s*\(|\bvoid\s+draw\s*\(|\bsize\s*\(|\bbackground\s*\(/.test(trimmed)) return 'processing';
  if (/\b(machine|bits|section|global|extern)\b|^\s*(mov|lea|add|sub|jmp|cmp|push|pop|call|ret)\b/im.test(trimmed)) return 'nasm';
  if (/\bresource\s+"[\w_]+"|\bprovider\s+"[\w_]+"/.test(trimmed)) return 'hcl';
  if (/\bserver\s*{|\blocation\s+[/{]/.test(trimmed)) return 'nginx';
  return 'text';
}

function isBashSnippet(code: string): boolean {
  return (
    /^\s*(?:sudo\s+)?(?:apt|brew|yum|dnf|pacman|npm|pnpm|yarn|bun|node|deno|git|cargo|rustc|go|python|pip|uv|pytest|npx|make|cmake|gradle|mvn|docker|docker-compose|kubectl|helm|terraform|ssh|scp|rsync|curl|wget|grep|sed|awk|find|cat|ls|cd|mkdir|rm|cp|mv|chmod|chown|tar|unzip)\b/m.test(code) ||
    /^\s*[A-Za-z_][A-Za-z0-9_]*=.+\s+(?:[A-Za-z_][A-Za-z0-9_]*=.+\s+)*\w+/m.test(code) ||
    /\b(if|then|fi|for|do|done|case|esac)\b/.test(code) ||
    /\$\(|\$\{[^}]+}|\|\s*(grep|sed|awk|jq|xargs)\b/.test(code)
  );
}

function isPowerShellSnippet(code: string): boolean {
  const commandStart =
    /^\s*(pwsh|powershell)(?:\.exe)?\b/i.test(code) ||
    /^\s*(Get|Set|New|Remove|Start|Stop|Write|Read|Select|Where|ForEach|Invoke|Import|Export|Test|Format|Out|Add|Clear|Copy|Move|Join|Split|Resolve|ConvertTo|ConvertFrom)-[A-Za-z]+\b/m.test(code);
  const variableAssignment = /^\s*\$[A-Za-z_][\w:.-]*\s*=/m.test(code);
  const powershellOperators = /\b(if|elseif|else|foreach|while|switch)\s*\(|\b(Test-Path|Format-List|Format-Table|Select-Object|Write-Host|Write-Error|Get-ChildItem|Get-Item|Set-Location)\b/i.test(code);
  const powershellSyntax = /-LiteralPath\b|-ErrorAction\b|-Force\b|-Recurse\b|-AutoSize\b|\$\w+|\|\s*(Select-Object|Where-Object|Format-Table|Format-List)\b/i.test(code);
  return commandStart || (variableAssignment && (powershellOperators || powershellSyntax)) || (powershellOperators && powershellSyntax);
}

function isBatchSnippet(code: string): boolean {
  return (
    /^\s*if\s+(?:not\s+)?(?:exist\b|defined\b|errorlevel\b)/im.test(code) ||
    /^\s*(cmd(?:\.exe)?\s+\/[ck]|dir\b|copy\b|xcopy\b|robocopy\b|del\b|erase\b|type\b|ren\b|rename\b|move\b|set\b|echo\b|call\b|start\b|taskkill\b|tasklist\b|where\b)/i.test(code) ||
    /(?:^|\s)(%[A-Za-z_][\w]*%|%%[A-Za-z])/.test(code) ||
    /^\s*@?echo\s+off\b/im.test(code) ||
    /\b(if|for)\s+(?:\/[a-z]\s+)?%/i.test(code)
  );
}

function normalizeLanguage(language?: string): string {
  const raw = language?.trim().toLowerCase();
  if (!raw) return '';
  if (raw.startsWith('language-')) return normalizeLanguage(raw.slice('language-'.length));
  const aliases: Record<string, string> = {
    shell: 'bash',
    bash: 'bash',
    sh: 'bash',
    zsh: 'bash',
    fish: 'bash',
    ps: 'powershell',
    ps1: 'powershell',
    pwsh: 'powershell',
    powershell: 'powershell',
    cmd: 'batch',
    bat: 'batch',
    batchfile: 'batch',
    batch: 'batch',
    dos: 'batch',
    'cmd script': 'batch',
    js: 'javascript',
    jscript: 'javascript',
    jse: 'javascript',
    jsx: 'jsx',
    ts: 'typescript',
    tsx: 'tsx',
    py: 'python',
    pyw: 'python',
    python3: 'python',
    micropython: 'python',
    micro_python: 'python',
    rs: 'rust',
    rustlang: 'rust',
    golang: 'go',
    cc: 'cpp',
    cxx: 'cpp',
    csharp: 'csharp',
    'c#': 'csharp',
    cs: 'csharp',
    fsharp: 'fsharp',
    'f#': 'fsharp',
    fs: 'fsharp',
    cplusplus: 'cpp',
    'c++': 'cpp',
    'cc++': 'cpp',
    cpp: 'cpp',
    objective: 'objectivec',
    'objective-c': 'objectivec',
    objc: 'objectivec',
    objectivec: 'objectivec',
    kt: 'kotlin',
    kts: 'kotlin',
    groovy: 'groovy',
    gradle: 'groovy',
    html: 'markup',
    xml: 'markup',
    svg: 'markup',
    yml: 'yaml',
    md: 'markdown',
    docker: 'docker',
    dockerfile: 'docker',
    tf: 'hcl',
    terraform: 'hcl',
    plsql: 'plsql',
    'pl/sql': 'plsql',
    tsql: 'sql',
    't-sql': 'sql',
    commonlisp: 'lisp',
    'common-lisp': 'lisp',
    'common lisp': 'lisp',
    clisp: 'lisp',
    lisp: 'lisp',
    scheme: 'scheme',
    racket: 'racket',
    asm: 'nasm',
    assembly: 'nasm',
    assembler: 'nasm',
    x86asm: 'nasm',
    x86: 'nasm',
    verilog: 'verilog',
    systemverilog: 'verilog',
    vhdl: 'vhdl',
    scratch: 'text',
    processing: 'processing',
    solidity: 'solidity',
  };
  return aliases[raw] || EXTENSION_LANGUAGES[raw] || raw;
}

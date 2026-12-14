"""补充扫描：专门抓 scan.py 的盲区——错误位置上的字符串字面量。只读，不修改文件。

抓这些写法（字面量里至少有两个英文单词，或含中日韩字符）：
  Err("...".into())   Err("...".to_string())   Err("...")
  .ok_or("...")       .ok_or_else(|| "...".into())   .map_err(|_| "...")
  return Err(... "..." ...)   reason: "...".into()
排除：已经包在 t()/t_with_params() 里的、#[cfg(test)] mod tests 之后、注释、日志宏、expect/unwrap/panic/assert 的内部消息。
用法: python scan2.py <文件名...> | --all
"""
import re, glob, os, sys

ROOT = 'D:/poem/poemcomputer/crates/poem-cli/src/'
CJK = re.compile(r'[\u4e00-\u9fff]')
LIT = re.compile(r'"((?:[^"\\]|\\.)*)"')
POS = re.compile(r'(Err\(|ok_or\(|ok_or_else\(|map_err\(|reason:|return Err|\.into\(\)\)|bail)')
NEG = re.compile(r'(\bt\(|t_with_params\(|tracing::|warn!|info!|error!|debug!|trace!|log::|expect\(|unwrap|panic!|assert|unreachable|todo!|eprintln!)')
SKIP = ('prompt_protocol.rs', 'tui_app.rs', 'theme.rs', 'passes.rs', 'debug.rs', 'usage.rs', 'summary.rs', 'exit.rs')


def human(s):
    s = s.strip()
    if len(s) < 6:
        return False
    if CJK.search(s):
        return True
    return ' ' in s and re.match(r"^[A-Za-z][A-Za-z0-9'`,.:;!?()/\-{}\[\]<>=_ ]*$", s) is not None


def body_of(src):
    m = re.search(r'#\[cfg\(test\)\]\s*\n\s*(?:pub\s+)?mod\s+\w*tests?\w*\s*\{', src)
    return src if m is None else src[:m.start()]


def scan(name):
    src = open(ROOT + name, encoding='utf-8', errors='ignore').read()
    hits = []
    lines = body_of(src).split('\n')
    for no, line in enumerate(lines, 1):
        st = line.strip()
        if st.startswith('//') or st.startswith('#['):
            continue
        if NEG.search(st):
            continue
        # 单行判断；多行 Err(\n "..." \n) 用上一行的上下文
        ctx = st + ' ' + (lines[no - 2].strip() if no >= 2 else '')
        if not POS.search(ctx):
            continue
        for m in LIT.finditer(line):
            if human(m.group(1)):
                hits.append((no, m.group(1)))
    return hits


args = sys.argv[1:]
if not args:
    print(__doc__)
    sys.exit(0)
args = [a.strip() for a in args]  # 清单文件可能是 CRLF 行尾，去掉多余的回车符
names = sorted(os.path.basename(p) for p in glob.glob(ROOT + '*.rs')) if args == ['--all'] else args
total = 0
for n in names:
    if n in SKIP:
        continue
    h = scan(n)
    total += len(h)
    if args != ['--all']:
        print('== %s: %d remaining' % (n, len(h)))
        for no, s in h[:400]:
            print('  %d: %s' % (no, s[:140]))
    elif h:
        print('%5d %s' % (len(h), n))
print('TOTAL remaining (scan2):', total)

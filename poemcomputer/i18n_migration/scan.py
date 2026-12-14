"""只读扫描：统计 poem-cli 里还没接入语言系统的面向用户文案。不修改任何文件。
用法: python scan.py <文件名...>      例: python scan.py args.rs session.rs
      python scan.py --all            全部文件汇总
输出每个文件的剩余条数和条目(行号 + 原文)。
排除: #[cfg(test)] 之后的测试代码、注释、已走 t()/t_with_params() 的行、发给模型的提示词文件。
"""
import re, glob, sys, os
ROOT = 'D:/poem/poemcomputer/crates/poem-cli/src/'
CJK = re.compile(r'[\u4e00-\u9fff]')
SINKS = re.compile(r'(println!|eprintln!|format!|UiNode::text|UiNode::styled_text|with_description|\.push\(|reason:|Err\(|write!|writeln!|to_string\(\)|\.into\(\)|tracing::|log::|warn!|info!|error!|debug!)')
LIT = re.compile(r'"((?:[^"\\]|\\.)*)"')
SKIP = ('prompt_protocol.rs',)


def human(s):
    s = s.strip()
    if len(s) < 4:
        return False
    if CJK.search(s):
        return True
    return bool(re.match(r"^[A-Za-z][A-Za-z'`,.:;!?()/\-{}\[\]<>= ]*$", s)) and ' ' in s


def scan(name):
    src = open(ROOT + name, encoding='utf-8', errors='ignore').read()
    # 只跳过真正的测试模块（#[cfg(test)] 紧跟 mod tests），不能把中间仅供测试的辅助函数之后的生产代码也丢掉。
    m = re.search(r'#\[cfg\(test\)\]\s*\n\s*(?:pub\s+)?mod\s+\w*tests?\w*\s*\{', src)
    body = src if m is None else src[:m.start()]
    hits = []
    for no, line in enumerate(body.split('\n'), 1):
        st = line.strip()
        if st.startswith('//') or st.startswith('#['):
            continue
        if re.search(r'\bt\(|t_with_params\(|assert', st):
            continue
        if not SINKS.search(st):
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
        print(f'== {n}: {len(h)} remaining')
        for no, s in h[:400]:
            print(f'  {no}: {s[:140]}')
    elif h:
        print(f'{len(h):5d} {n}')
print('TOTAL remaining:', total)

"""按 scan.py 与 scan2.py 的并集，把剩余文件均衡分成 N 块，写 block_<名字><i>_files.txt。只读源码。
用法: python make_blocks.py <前缀> <块数> [排除文件名...]
"""
import re, sys

base = 'D:/poem/poemcomputer/i18n_migration/'
prefix, n = sys.argv[1], int(sys.argv[2])
exclude = set(sys.argv[3:]) | {'tui_app.rs', 'theme.rs', 'passes.rs', 'debug.rs', 'usage.rs', 'summary.rs', 'exit.rs'}


def load(name):
    d = {}
    for line in open(base + 'reports/' + name, encoding='utf-8'):
        m = re.match(r'\s*(\d+) (\S+\.rs)', line)
        if m:
            d[m.group(2)] = int(m.group(1))
    return d


a, b = load('scan_now.txt'), load('scan2_now.txt')
weight = {f: max(a.get(f, 0), b.get(f, 0)) for f in set(a) | set(b) if f not in exclude}
files = sorted(weight, key=lambda f: -weight[f])
blocks = [[] for _ in range(n)]
sums = [0] * n
for f in files:
    i = sums.index(min(sums))
    blocks[i].append(f)
    sums[i] += weight[f]
for i, block in enumerate(blocks, 1):
    open(base + 'block_%s%d_files.txt' % (prefix, i), 'w').write('\n'.join(block) + '\n')
    print('%s%d: %d files, ~%d items' % (prefix, i, len(block), sums[i - 1]))

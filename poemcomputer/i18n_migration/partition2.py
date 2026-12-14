import re,json
rows=[]
for line in open('reports/baseline_scan.txt',encoding='utf-8'):
    m=re.match(r'\s*(\d+) (\S+\.rs)',line)
    if m: rows.append((int(m.group(1)),m.group(2)))
rows.sort(reverse=True)
blocks={k:[] for k in 'ABCD'}; sums={k:0 for k in 'ABCD'}
for c,n in rows:
    k=min(sums,key=sums.get); blocks[k].append(n); sums[k]+=c
for k in 'ABCD': print(k,sums[k],len(blocks[k]))
json.dump(blocks,open('partition.json','w'),indent=1)

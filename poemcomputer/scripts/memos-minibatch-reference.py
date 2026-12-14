"""Test-only sklearn 1.8.0 differential fixtures; production is Rust."""
import sys, json
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'artifacts/memos-reference-python'))
import numpy as np
from sklearn.cluster import MiniBatchKMeans
cases = [
 ('separated', [[(i % 3) * 100., (i // 3)*.01] for i in range(60)], 3),
 ('identical', [[1.,1.] for _ in range(25)], 2),
 ('overlap', [[np.sin(i*.3), np.cos(i*.11), (i%7)*.1] for i in range(100)], 5),
 ('large', [[np.sin(i*.3), np.cos(i*.11), (i%7)*.1] for i in range(900)], 8),
 ('sparse_groups', [[0.,0.] for _ in range(94)] + [[float(i),float(i)] for i in range(6)], 5),
 ('single', [[float(i),float(i%3)] for i in range(30)], 1),
]
result=[]
for name,x,k in cases:
 model=MiniBatchKMeans(n_clusters=k,batch_size=256,random_state=42).fit(np.array(x))
 result.append(dict(name=name,x=x,k=k,labels=model.labels_.tolist(),centers=model.cluster_centers_.tolist(),steps=model.n_steps_,inertia=model.inertia_))
Path('crates/poem-memory/third_party/memos/minibatch-fixtures.json').write_text(json.dumps(result,indent=2),encoding='utf-8')
print([(r['name'],r['steps']) for r in result])

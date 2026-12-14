import React from 'react';
import {createRoot} from 'react-dom/client';
import {CodeBlock} from './src/components/common/CodeBlock';
import './src/index.css';
createRoot(document.getElementById('test-root')!).render(<main className="p-4 space-y-4"><div data-testid="rust"><CodeBlock language="rust" code={'fn main() { println!("hello"); }'} /></div><div data-testid="python"><CodeBlock language="python" code={'def greet():\n    return "hello"'} /></div><div data-testid="xml"><CodeBlock language="xml" code={'<root attribute="value">text</root>'} /></div></main>);

// responseError of apps/research-ui/block_graph.js, the reason a refused read
// shows, for checks that run parts of the page's scripts on their own.
import {readFileSync} from 'node:fs';

const text = readFileSync(new URL('../apps/research-ui/block_graph.js', import.meta.url), 'utf8');
const start = text.indexOf('async function responseError(');
const end = text.indexOf('\n}\n', start) + 3;
if (start < 0 || end < 3) throw new Error('block_graph.js no longer defines responseError');
export const responseErrorSource = text.slice(start, end);

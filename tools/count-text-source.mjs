// The page's count helper as source, for checks that run one UI script on its
// own. index.html loads count_text.js before every script that calls it.
import {readFileSync} from 'node:fs';

export const countTextSource = readFileSync(new URL('../apps/research-ui/count_text.js', import.meta.url), 'utf8');

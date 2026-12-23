// Offline Origin Trace UI model checks. No rendered browser QA is performed.
//
//   node tools/check-origin-trace-debugger.mjs --field-provenance-only [repository-root]
//
// The command line and shared fixtures live in origin-trace-debugger-check/harness.mjs.
// The case modules beside it run one at a time in the order imported below; a
// later module may import fixtures that an earlier one built.
import {checkSourceWindowModel} from './check-source-window.mjs';
import {checkConsoleDOM, checkTrafficBesideConsole} from './check-console-workspace.mjs';
import {checkNativeConsoleLiveDocuments} from './check-native-console-live-documents.mjs';
import {checkFloat32Model} from './check-float32-ui.mjs';
import {checkCollectionController} from "./check-origin-trace-collection.mjs";
import {checkInvestigationCore} from "./check-investigation-navigation.mjs";
import {checkAnalystController, checkAnalystRunner} from './check-analyst-editor.mjs';
import {checkNotebookCore} from './check-investigation-notebook.mjs';
import {checkCommandPalette} from './check-command-palette.mjs';
import {checkSourceTreeModel} from "./check-source-tree-model.mjs";
import {root} from './origin-trace-debugger-check/harness.mjs';

await checkSourceWindowModel(root);
await checkSourceTreeModel(root);
await checkConsoleDOM(root);
await checkTrafficBesideConsole(root);
await checkNativeConsoleLiveDocuments(root);
await checkCollectionController(root);
await checkInvestigationCore(root);
await checkCommandPalette(root);
await checkNotebookCore(root);
await checkAnalystController(root);
await checkAnalystRunner(root);
await checkFloat32Model(root);

await import('./origin-trace-debugger-check/app-shell.mjs');
await import('./origin-trace-debugger-check/evidence-package.mjs');
await import('./origin-trace-debugger-check/console-wasm-models.mjs');
await import('./origin-trace-debugger-check/package-panel.mjs');
await import('./origin-trace-debugger-check/traffic-table-comparison.mjs');
await import('./origin-trace-debugger-check/traffic-requests.mjs');
await import('./origin-trace-debugger-check/sources-ownership.mjs');
await import('./origin-trace-debugger-check/sources-derived-history.mjs');
await import('./origin-trace-debugger-check/canvas-ownership.mjs');
await import('./origin-trace-debugger-check/sources-browser-fixture.mjs');
await import('./origin-trace-debugger-check/evidence-workspace.mjs');
await import('./origin-trace-debugger-check/evidence-links.mjs');
await import('./origin-trace-debugger-check/browser-fixtures.mjs');

console.log('PASS retained native/offline UI models; no rendered browser QA performed');

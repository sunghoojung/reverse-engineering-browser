// OriginTraceApp.swift held the application delegate, its reb:// scheme
// handler and their helpers. They are split by responsibility across these
// files, all compiled into the app by scripts/build-research-app.sh. Checks
// that read the native app as text read every one of them, so a new entry path
// or a second answer to a route in any of them is still seen.
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';

export const nativeAppSourceFiles = [
  'OriginTraceApp.swift',
  'NativeUIURL.swift',
  'SchemeTaskRegistry.swift',
  'EvidenceStores.swift',
  'LocalContentHandler.swift',
  'LocalContentHandler+APICollection.swift',
  'LocalContentHandler+AnalystWorkspace.swift',
  'LocalContentHandler+AnalystRunner.swift',
  'LocalContentHandler+Artifacts.swift',
  'LocalContentHandler+RequestSignals.swift',
  'OriginTraceApp+Menus.swift',
  'OriginTraceApp+Settings.swift',
  'SettingsStoragePane.swift',
  'SessionStorage.swift',
  'AppearanceBridge.swift',
  'SettingsConnect.swift',
  'SettingsControls.swift',
  'SettingsCapturePane.swift',
  'SettingsAgentsPane.swift',
  'SettingsBrowserPane.swift',
  'SettingsAppearancePane.swift',
  'OriginTraceApp+SessionReview.swift',
  'OriginTraceApp+LiveSession.swift',
  'OriginTraceApp+Navigation.swift',
];

export async function readNativeAppSource(root) {
  const sources = await Promise.all(nativeAppSourceFiles.map(name =>
    readFile(join(root, 'apps/research-ui/macos', name), 'utf8')));
  return sources.join('\n');
}

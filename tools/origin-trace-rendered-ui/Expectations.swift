import Foundation

struct Expectations: Decodable {
  let hostileUrlMarker: String
  let hostileSourceMarker: String
  let hostileBytecodeMarkup: String
  let requestCount: Int
  let sourceLines: Int
  let namedGapReasons: [String]
  let requestBodyHost: String
  let requestBodyTarget: String
  let requestBodyMarker: String
  let metadataBodyHost: String
  let responseBodyHost: String
  let responseBodyMarker: String
  let budgetHost: String
  let diskReserveHost: String
  let headerValueMarker: String
  let cookieValueMarker: String
  let cachedHeadersHost: String
  let invocationArtifactId: String
  let minifiedArtifactId: String
  let memoryCacheHost: String
  let memoryCacheTarget: String
  let serviceWorkerFailedHost: String
  let serviceWorkerLostHost: String
  let invocationSiteStore: String
  let workerStackHost: String
  let workerStackPostingProcess: Int
  let registrantHost: String
  let debuggerProcess: Int
  let debuggerFrame: String
  let debuggerArtifactId: String
  let bodyCaseProcess: Int
  let reusedHost: String
  let reusedMarker: String
  let workerAnswerHost: String
  let partialHost: String
  let hexBodyHost: String
  let hexBodyBytes: Int
  let recordedSession: String
  let sessionPreferences: String
  let agentPreferences: String
  let settingsStore: String
  let launchSessionPreferences: String
  let launchSettingsStore: String

  static func load() throws -> Expectations {
    let text = try Harness.required(ProcessInfo.processInfo.environment, "REB_RENDERED_UI_EXPECT")
    return try JSONDecoder().decode(Expectations.self, from: Data(text.utf8))
  }
}

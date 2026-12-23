// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What the values of a stopped page read as. V8's own answers are written here
// as V8 writes them; tools/check-native-v8-runtime.py runs V8 itself.
#include <algorithm>
#include <string>

#include "harness.h"

namespace stand_in {
namespace {

// Stops the page with one frame that has one scope, and gives its object id.
std::string StopWithScope(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"exception","callFrames":[{"callFrameId":"f0",
      "scopeChain":[{"type":"local","object":{"objectId":"scope"}}]}]})");
  return tab.StoppedState().Word("pause.frames.0.scopes.0.object_id");
}

void SetProperties(Tab& tab, std::string result) {
  tab.Do([&] {
    tab.page.answers["Runtime.getProperties"] = [result](const base::DictValue&) {
      return "\"result\":" + result;
    };
  });
}

void VariablesThatCannotBeRead(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  SetProperties(tab, R"({"result":[{"name":"gone"},{"name":"set","value":{"type":"undefined"}},
      {"name":"lazy","get":{"type":"function"},"set":{"type":"undefined"}},
      {"name":"sink","get":{"type":"undefined"},"set":{"type":"function"}}],"total":4})");
  const Reply reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "properties.items.0.kind", "unavailable");
  CheckWord(reply, "properties.items.0.text", "(not available)");
  CheckWord(reply, "properties.items.1.kind", "undefined");
  CheckWord(reply, "properties.items.1.text", "undefined");
  CheckWord(reply, "properties.items.2.text", "(getter)");
  CheckWord(reply, "properties.items.3.text", "(setter)");
}

// V8 answers a read that threw with what was thrown in place of a value, as for
// the export of a module that has not run its declaration.
void ReadsThatThrew(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  SetProperties(tab, R"({"result":[{"name":"later","wasThrown":true,"value":{"type":"object",
      "subtype":"error","description":"ReferenceError: later is not \ud83d defined\n    at m.mjs:3",
      "objectId":"thrown"}},{"name":"odd","wasThrown":true,"value":{"type":"number","value":1}},
      {"name":"early","value":{"type":"object","description":"Error: kept\n    at m.mjs:2",
      "objectId":"early"}}],"total":3})");
  Reply reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "status", "ok");
  CheckWord(reply, "properties.items.0.name", "later");
  CheckWord(reply, "properties.items.0.kind", "unavailable");
  CheckWord(reply, "properties.items.0.text",
            "(not available: ReferenceError: later is not \xEF\xBF\xBD defined)");
  Check(reply.Number("properties.items.0.lone_surrogates") == 1, "a counted half in the reason");
  Check(reply.Null("properties.items.0.object_id"), "no object for what was thrown");
  CheckWord(reply, "properties.items.1.kind", "unavailable");
  CheckWord(reply, "properties.items.1.text", "(not available)");
  // An error the page holds is a value like any other.
  CheckWord(reply, "properties.items.2.kind", "object");
  CheckWord(reply, "properties.items.2.text", "Error: kept\n    at m.mjs:2");
  Check(!reply.Null("properties.items.2.object_id"), "an object that opens");

  // A listing that threw is no empty object.
  SetProperties(tab, R"({"result":[],"exceptionDetails":{"exceptionId":1,"text":"Uncaught",
      "lineNumber":0,"columnNumber":0,"exception":{"type":"object","subtype":"error",
      "description":"RangeError: too many\n    at a.js:1","objectId":"why"}}})");
  reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "status", "unknown_object");
  CheckWord(reply, "reason", "V8 could not list the object. value holds its error.");
  CheckWord(reply, "value.kind", "error");
  CheckWord(reply, "value.text", "RangeError: too many");
  Check(reply.Null("value.object_id"), "no object for the error of a listing");
  Check(reply.Null("properties"), "no rows of a listing that threw");
  SetProperties(tab, R"({"result":[],"exceptionDetails":{"exceptionId":1,"text":"Uncaught 5"}})");
  reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "value.text", "Uncaught 5");
}

void ScopeWithLoneSurrogates(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  SetProperties(tab, R"({"result":[{"name":"a","value":{"type":"string","value":"\ud83d"}},
      {"name":"b\udc00","value":{"type":"string","value":"\uf8fe1"}},
      {"name":"c","value":{"type":"string","value":"\u0000\\ud800"}}],"total":3})");
  const Reply reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "status", "ok");
  CheckWord(reply, "properties.items.0.text", "\"\xEF\xBF\xBD\"");
  Check(reply.Number("properties.items.0.lone_surrogates") == 1, "a counted half");
  CheckWord(reply, "properties.items.1.name", "b\xEF\xBF\xBD");
  Check(reply.Number("properties.items.1.name_lone_surrogates") == 1, "a counted half in a name");
  // The mark this uses on the way is an ordinary character of a page.
  CheckWord(reply, "properties.items.1.text",
            "\"\xEF\xA3\xBE"
            "1\"");
  Check(!reply.At("properties.items.1.lone_surrogates"), "no half where there is none");
  CheckWord(reply, "properties.items.2.text", R"("\u0000\\ud800")");
}

void ValuesThatRan(Tab& tab) {
  StopWithScope(tab);
  const auto answer = [&tab](std::string text) {
    tab.Do([&] {
      tab.page.answers["Debugger.evaluateOnCallFrame"] = [text](const base::DictValue&) {
        return text;
      };
    });
    return tab.Evaluate(Tab::kTop);
  };
  Reply reply = answer(R"("result":{"result":{"type":"string","value":"\ude00"}})");
  CheckWord(reply, "status", "ok");
  CheckWord(reply, "value.text", "\"\xEF\xBF\xBD\"");
  reply = answer(R"("result":{"result":{"type":"object","description":"Error: x","objectId":"e"},
      "exceptionDetails":{"text":"Uncaught"}})");
  CheckWord(reply, "status", "evaluation_error");
  CheckWord(reply, "value.text", "Error: x");
  Check(reply.Is("value.threw", true), "a value that was thrown");
  // V8 ends an expression that takes too long with an error of its own.
  reply = answer(R"("error":{"code":-32000,"message":"Execution was terminated"})");
  CheckWord(reply, "status", "evaluation_error");
  CheckWord(reply, "value.kind", "error");
  CheckWord(reply, "value.text", "Execution was terminated");
  // One that ran and whose answer cannot be read never reads as refused.
  reply = answer("\"result\":{\"result\":{\"type\":\"string\",\"value\":\"\x02\"}}");
  CheckWord(reply, "status", "evaluation_error");
  Check(reply.Word("value.text").find("ran") != std::string::npos, "an answer that says it ran");
  const std::string exact(reb::kNativeDebuggerPauseExpressionBytes, '1');
  CheckWord(tab.Evaluate(Tab::kTop, exact + "1"), "status", "invalid_input");
}

// V8 makes only the rows it is asked for: an object of 100 million elements
// answers like one of ten.
void LargeObjectInPages(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  constexpr double kTotal = 3000000000.0;
  std::vector<std::pair<double, int>> asked;
  tab.Do([&] {
    tab.page.answers["Runtime.getProperties"] = [&asked](const base::DictValue& params) {
      const double offset = params.FindDouble("offset").value_or(-1);
      const int limit = params.FindInt("limit").value_or(-1);
      asked.emplace_back(offset, limit);
      std::string rows;
      for (int at = 0; at < limit && offset + at < kTotal; ++at) {
        rows += (rows.empty() ? "" : ",") + std::string(R"({"name":"n","value":{"type":"number",
            "value":0,"description":"0"}})");
      }
      return R"("result":{"result":[)" + rows + R"(],"total":3000000000})";
    };
  });
  Reply reply = tab.Properties(Tab::kTop, scope);
  Check(reply.Number("properties.total") == kTotal, "the real total");
  Check(reply.At("properties.items")->GetIfList()->size() == reb::kNativeDebuggerPausePropertyPage,
        "one page");
  CheckWord(reply, "properties.next_offset", "64");
  reply = tab.Properties(Tab::kTop, scope, R"(,"offset":2999999990,"limit":1024)");
  Check(reply.At("properties.items")->GetIfList()->size() == 10, "the last rows");
  Check(reply.Null("properties.next_offset"), "no page after the last");
  reply = tab.Properties(Tab::kTop, scope, R"(,"offset":0,"limit":999999)");
  tab.Do([&] {
    for (const auto& [offset, limit] : asked) {
      Check(limit >= 1 && limit <= static_cast<int>(reb::kNativeDebuggerPausePropertyPageLimit),
            "a page V8 was asked for with a bound");
    }
    Check(asked.size() == 3, "one question for each page");
  });
}

// Rows whose texts are long make a page shorter, never a reply too long, and
// the next page starts at the first row left out.
void LongRows(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  tab.Do([&] {
    tab.page.answers["Runtime.getProperties"] = [](const base::DictValue& params) {
      const int offset = params.FindInt("offset").value_or(0);
      std::string rows;
      for (int at = offset; at < 1024; ++at) {
        rows += (rows.empty() ? "" : ",") + std::string(R"({"name":"r)") + std::to_string(at) +
                R"(","value":{"type":"string","value":")" + std::string(4096, '<') + "\"}}";
      }
      return R"("result":{"result":[)" + rows + R"(],"total":1024})";
    };
  });
  int seen = 0;
  std::string next = "0";
  while (next != "(no text)") {
    const Reply reply = tab.Properties(Tab::kTop, scope, ",\"limit\":1024,\"offset\":" + next);
    CheckWord(reply, "status", "ok");
    const base::ListValue& items = *reply.At("properties.items")->GetIfList();
    Check(!items.empty(), "a page that moves on");
    CheckWord(reply, "properties.items.0.name", "r" + std::to_string(seen));
    Check(reply.Is("properties.items.0.truncated", true), "a text that says it was cut");
    seen += static_cast<int>(items.size());
    next = reply.Word("properties.next_offset");
  }
  Check(seen == 1024, "every row once");
}

void SlotsAndEntries(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  SetProperties(tab, R"({"result":[{"name":"own","value":{"type":"number","value":1,
      "description":"1"}}],"privateProperties":[{"name":"#secret","value":{"type":"string",
      "value":"s"}}],"internalProperties":[{"name":"[[Entries]][0]","value":{"type":"object",
      "description":"{\"k\" => 5}","objectId":"entry"}},{"name":"[[PromiseState]]","value":
      {"type":"string","value":"pending"}}],"total":4})");
  const Reply reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "properties.items.0.slot", "own");
  CheckWord(reply, "properties.items.1.slot", "private");
  CheckWord(reply, "properties.items.1.name", "#secret");
  CheckWord(reply, "properties.items.2.slot", "internal");
  CheckWord(reply, "properties.items.2.text", "{\"k\" => 5}");
  Check(reply.Word("properties.items.2.object_id") != "(no text)", "an entry that opens");
  CheckWord(reply, "properties.items.3.name", "[[PromiseState]]");
}

void DeepStack(Tab& tab) {
  tab.Select(Tab::kTop);
  std::string frames;
  for (int at = 0; at < 1500; ++at) {
    const std::string id = std::to_string(at);
    frames += (frames.empty() ? "" : ",") + std::string(R"({"callFrameId":"f)") + id +
              R"(","functionName":"g)" + id + R"(","this":{"objectId":"t)" + id +
              R"("},"scopeChain":[)";
    for (int scope = 0; scope < 6; ++scope) {
      frames += (scope == 0 ? "" : ",") +
                std::string(R"({"type":"closure","object":{"objectId":"s)") + id + "." +
                std::to_string(scope) + "\"}}";
    }
    frames += "]}";
  }
  tab.StopAt(*tab.top, R"({"reason":"exception","callFrames":[)" + frames + "]}");
  const Reply state = tab.StoppedState();
  Check(state.Number("pause.frames_recorded") == reb::kNativeDebuggerPauseFrameLimit,
        "every frame up to the bound");
  Check(state.Is("pause.frames_truncated", true), "a stack that says it was longer");
  const std::size_t shown = state.At("pause.frames")->GetIfList()->size();
  Check(shown > 256, "more frames than the old bound on objects held");
  Check(state.Is("pause.frames_omitted", shown < reb::kNativeDebuggerPauseFrameLimit),
        "frames that are left out by name");
  // An object found on a stack like this opens, and so does what is in it.
  SetProperties(tab, R"({"result":[{"name":"in","value":{"type":"object","description":"Object",
      "objectId":"inner"}}],"total":1})");
  const std::string last =
      state.Word("pause.frames." + std::to_string(shown - 1) + ".scopes.5.object_id");
  const Reply reply = tab.Properties(Tab::kTop, last);
  CheckWord(reply, "status", "ok");
  Check(reply.Word("properties.items.0.object_id") != "(no text)", "an object inside it");
  tab.Resume(Tab::kTop);
}

// Code nested deeper than a frame shows takes no ids for what is left out.
void DeeplyNestedScopes(Tab& tab) {
  tab.Select(Tab::kTop);
  std::string scopes;
  for (int at = 0; at < 200; ++at) {
    scopes += (scopes.empty() ? "" : ",") +
              std::string(R"({"type":"block","object":{"objectId":"s)") + std::to_string(at) +
              "\"}}";
  }
  tab.StopAt(*tab.top, R"({"reason":"exception","callFrames":[{"callFrameId":"f0","this":
      {"objectId":"self"},"scopeChain":[)" +
                           scopes + "]}]}");
  const Reply state = tab.StoppedState();
  constexpr std::size_t kShown = reb::kNativeDebuggerPauseScopeLimit;
  Check(state.At("pause.frames.0.scopes")->GetIfList()->size() == kShown, "the scopes shown");
  Check(state.Number("pause.frames.0.scopes_total") == 200, "a frame that says it has more");
  const std::string last =
      state.Word("pause.frames.0.scopes." + std::to_string(kShown - 1) + ".object_id");
  CheckWord(state, "pause.frames.0.this_object_id", std::to_string(std::stoull(last) + 1));
}

void WasmLocals(Tab& tab) {
  const std::string scope = StopWithScope(tab);
  tab.Do([&] {
    tab.page.answers["Runtime.getProperties"] = [](const base::DictValue& params) {
      const std::string* id = params.FindString("objectId");
      return id && *id == "w1"
                 ? std::string(R"("result":{"result":[{"name":"type","value":{"type":"string",
                       "value":"i64"}},{"name":"value","value":{"type":"bigint",
                       "unserializableValue":"-3n","description":"-3n"}}],"total":2})")
                 : std::string(R"("result":{"result":[{"name":"$x","value":{"type":"object",
                       "subtype":"wasmvalue","description":"i64","objectId":"w1"}}],"total":1})");
    };
  });
  const Reply reply = tab.Properties(Tab::kTop, scope);
  CheckWord(reply, "properties.items.0.name", "$x");
  CheckWord(reply, "properties.items.0.kind", "bigint");
  CheckWord(reply, "properties.items.0.text", "-3n");
  CheckWord(reply, "properties.items.0.wasm_type", "i64");
}

}  // namespace

void AddValueCases(std::vector<Case>& cases) {
  cases.insert(cases.end(), {{"variables that cannot be read", VariablesThatCannotBeRead},
                             {"reads that threw", ReadsThatThrew},
                             {"a scope with lone surrogates", ScopeWithLoneSurrogates},
                             {"expressions that ran", ValuesThatRan},
                             {"a large object in pages", LargeObjectInPages},
                             {"rows with long texts", LongRows},
                             {"private fields, slots and entries", SlotsAndEntries},
                             {"a deep stack", DeepStack},
                             {"deeply nested scopes", DeeplyNestedScopes},
                             {"Wasm locals", WasmLocals}});
}

}  // namespace stand_in

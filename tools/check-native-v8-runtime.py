#!/usr/bin/env python3
"""Build the pinned native V8 runtime tests, not a Brave/browser acceptance run.

This independent system-Clang profile does not fetch Chromium's binary
toolchains or hermetic Python, but for one pass of the arm64 job, which compiles
the patched sources with the browser's own Clang and its plugins. Authored C++
patches are unchanged and Brave-specific GN wiring is omitted.

With --v8-target-cpu arm64 the same x64 host builds V8 for arm64 and runs the
tests in V8's arm64 simulator. Generated code, Liftoff's arm64 macro assembler
and the arm64 builtins are then the ones an Apple Silicon browser uses. The C++
code around them is still x64, so the simulator says nothing about memory
ordering between threads, pointer signing or a macOS build.
"""

import argparse
import ast
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import subprocess
import tarfile
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
DEPOT_REV = "94e89b10b92cc9d6e58fc8d1b6474b7d29e8a114"
PUBLIC_TEST = "test-run-wasm/RebNativePublicQuickJSGuestState"
V8_TARGET_CPUS = ("x64", "arm64")
TEST_NAMES = [
    "RebNativeBrTableRuntimeDispatch",
    "RebNativeBrTableAdmissionPredicate",
    "RebNativeBrTablePreservesLiveValues",
    "RebNativeBrTableDisabledCompilation",
    "RebNativeBrTableDirectCaller",
    "RebNativeBrTableLeftLiftoff",
    "RebNativeBrTableFlagOffTurbofanHasNoScopeGap",
    "RebNativeBrTableJitlessUnsupported",
    "RebNativeBrTableJitlessFlagOffHasNoScopeGap",
    "RebNativeCallIndirectRuntimeDispatch",
    "RebNativeCallIndirectAdmissionPredicate",
    "RebNativeCallIndirectNullAndOutOfBounds",
    "RebNativeCallIndirectReturnCall",
    "RebNativeCallIndirectPreservesLiveValues",
    "RebNativeCallIndirectDisabledCompilation",
    "RebNativeCallIndirectLeftLiftoff",
    "RebNativeBrTablePhysicalOnlyHasNoGuestMetadata",
    "RebNativeGuestLargeLocalIndexAndMemory",
    "RebNativeGuestHelperImportAndExceptionScope",
    "RebNativeGuestAdmissionPolicyReplacement",
    "RebNativeGuestRejectedModuleIsNotReadmitted",
    "RebNativeGuestPhysicalObserverClearsCallback",
    "RebNativeGuestPhysicalObserverDisablesReplacement",
    "RebNativeGuestPhysicalObserverReplacesPolicy",
    "RebNativeGuestSelectedAncestorAndDropBarrier",
    "RebNativeGuestDepthAndCounterExhaustionFailClosed",
    "RebNativeGuestDistinctInstances",
    "RebNativeGuestWeakIdentityLifetime",
    "RebNativeGuestDescriptorBudgetRejectsOverflow",
    "RebNativeGuestZeroLocalDescriptorBudget",
    "RebNativeGuestNestedActivationExactParent",
    "RebNativeGuestParentUnresolvedFailsClosed",
    "RebNativeGuestParentBarrierCoversEveryDispatcher",
    "RebNativeGuestParentWalkNeedsEnabledCapture",
    "test-api/RebNativeJsDispatchDisabledAndUnarmedBytecodeIdentity",
    "test-api/RebNativeJsDispatchSelectorKinds",
    "test-api/RebNativeJsDispatchIndexedCallHandlerSpan",
    "test-api/RebNativeJsDispatchEvalAndFunction",
    "test-api/RebNativeCompiledScriptEvalNeedsNoCodeGenerationPolicy",
    "test-api/RebNativeCompiledScriptFunctionConstructor",
    "test-api/RebNativeCompiledScriptNestedEvalChains",
    "test-api/RebNativeCompiledScriptEvalCacheHitKeepsScriptId",
    "test-api/RebNativeCompiledScriptKeepsOriginOffsets",
    "test-api/RebNativeCompiledScriptModule",
    "test-api/RebNativeCompiledScriptWrappedFunction",
    "test-api/RebNativeCompiledScriptCodeCacheConsumer",
    "test-api/RebNativeCompiledScriptStreaming",
    "test-api/RebNativeCompiledScriptDisabledRunsNothing",
    "test-api/RebNativeCompiledScriptSyntaxErrors",
    "test-api/RebNativeCompiledScriptStreamingSyntaxError",
    "test-api/RebNativeCompiledScriptBlockedByCodeGenerationPolicy",
    "test-api/RebNativeCompiledScriptCrossRealmSyntaxError",
    "test-api/RebNativeCompiledScriptLoneSurrogateSource",
    "test-api/RebNativeCompiledScriptInlineModuleAndHandlerAttribute",
    "test-api/RebNativeCompiledScriptFailuresDisabledRunNothing",
    "test-api/RebNativeWasmBytesJavaScriptApi",
    "test-api/RebNativeWasmBytesInvalidBytesAreRecorded",
    "test-api/RebNativeWasmBytesRefusedByThePolicyAreRecorded",
    "test-api/RebNativeWasmBytesRefusedBeforeTheyAreReadAreRecorded",
    "test-api/RebNativeWasmBytesValidateIsRecorded",
    "test-api/RebNativeWasmBytesDisabledReportsNothing",
    "test-api/RebNativeWasmBytesEmbedderCompile",
    "test-api/RebNativeWasmBytesNeedNoCallback",
    "test-wasm-shared-engine/RebNativeWasmBytesImported",
    "test-wasm-serialization/RebNativeWasmBytesDeserialized",
    "test-streaming-compilation/RebNativeWasmBytesStreaming",
    "test-streaming-compilation/RebNativeWasmBytesStreamingInvalid",
    "test-streaming-compilation/RebNativeWasmBytesStreamingAborted",
    "test-streaming-compilation/RebNativeWasmBytesStreamingRepeated",
    "test-api/RebNativePromiseRegistrations",
    "test-api/RebNativePromiseRegistrationsNeedTheFlag",
    "test-api/RebNativeJsDispatchLateArmingAndLazyFunctions",
    "test-api/RebNativeJsDispatchFlushRegenerationAndRearm",
    "test-api/RebNativeJsDispatchCompilePathOnlyForArmedScripts",
    "test-api/RebNativeJsDispatchStreamedArmedScriptCompilesOnMainThread",
    "test-api/RebNativeJsDispatchSparkplugAndNoOptimization",
    "test-api/RebNativeJsDispatchParentActivation",
    "test-api/RebNativeJsDispatchParentsAcrossManyFunctionsAndActivations",
    "test-api/RebNativeJsDispatchAdmissionAndSiteCap",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsAliasedCall",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsSelfCall",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsCompareChain",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsRefusedAndUncalled",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsAreInvisibleToThePage",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsBytecodeLifetime",
    "test-reb-js-dispatch-reads/RebJsDispatchReadsAnchorOperand",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersKeepTheirOwnSitesAndRecords",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersFollowTheConfigurationAndEndWhole",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersTerminatedInsideADispatch",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersArmedLateReportAtTheNextCompile",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersReportWhenTheConfigurationArrives",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersEndWhileConfigurationsArrive",
    "test-reb-js-dispatch-workers/RebJsDispatchWorkersRefuseAnotherIsolatesCodeCache",
    "test-api/RebNativeJsInvocationDisabledAndUnarmedBytecodeIdentity",
    "test-api/RebNativeJsInvocationCompilePathOnlyForArmedScripts",
    "test-api/RebNativeJsInvocationArgumentsAndSynchronousSettlement",
    "test-api/RebNativeJsInvocationPromiseJobsAndDigest",
    "test-api/RebNativeJsInvocationInterleavedAsyncCallsKeepTheirIds",
    "test-api/RebNativeJsInvocationRevisionKeepsCallsInFlight",
    "test-api/RebNativeJsInvocationPreservesEmbedderData",
    "test-api/RebNativeJsInvocationLeavesUnhandledRejectionVisible",
    "test-api/RebNativeJsInvocationAdmissionAndUnsupportedKinds",
    "test-api/RebNativeJsInvocationArmsEverySite",
    "test-api/RebNativeJsInvocationReportsWhenTheSitesChange",
    "test-reb-recording/RebRecordingIsOffByDefault",
    "test-reb-recording/RebRecordingKeepsWhatCameBeforeTheSink",
    "test-reb-recording/RebRecordingGeneratedCodeView",
    "test-reb-recording/RebRecordingBlobKeepsEveryByte",
    "test-reb-recording/RebRecordingEndsWhereTheSinkSays",
    "test-reb-recording/RebRecordingDetachKeepsTheLastBits",
    "test-reb-recording/RebRecordingCountsABeginningThatFoundNoRoom",
    "test-reb-recording/RebRecordingCountsABeginningWithoutASink",
    "test-reb-recording/RebRecordingNamesItsOwnPlace",
    "test-reb-recording/RebRecordingWideFunctionNumber",
    "test-reb-recording/RebRecordingCutAnywhereIsAPrefix",
    "test-reb-recording/RebRecordingSkipsASnapshotBuilder",
    "test-reb-inspector-pages/RebInspectorPagesCoverEveryKindOfObject",
    "test-reb-inspector-pages/RebInspectorPageOfALargeArrayIsSmall",
    "test-reb-inspector-pages/RebInspectorPageCostIsPrinted",
    "test-reb-inspector-pages/RebInspectorWholeReadIsUnchanged",
    "test-reb-inspector-pages/RebInspectorCutsTexts",
    "test-reb-inspector-pages/RebInspectorUnavailableVariableHasNoValue",
    "test-reb-inspector-pages/RebInspectorDescribesWithoutThePage",
    "test-reb-inspector-pages/RebInspectorStopsAtAnErrorThatNeverEnds",
    "test-reb-inspector-pages/RebInspectorNamesAnExportThatHasNotRun",
    "test-reb-inspector-pages/RebInspectorNamesConditionsThatCannotWork",
    "test-reb-inspector-pages/RebInspectorTakesAWaitingPauseBack",
    "test-reb-inspector-pages/RebInspectorReadsWasmLocalsWithoutThePage",
    "test-reb-inspector-stops/RebInspectorPauseWaitsForItsDocument",
    "test-reb-inspector-stops/RebInspectorPauseStopsInACallFromBesideIt",
    "test-reb-inspector-stops/RebInspectorPauseComesBackToItsDocument",
    "test-reb-inspector-stops/RebInspectorPauseInAScriptIsOneStop",
    "test-reb-inspector-stops/RebInspectorPauseComesBackToItsWasm",
    "test-reb-inspector-stops/RebInspectorStepStaysInItsDocument",
    "test-reb-inspector-stops/RebInspectorSharedScriptStopsInItsDocument",
    "test-reb-inspector-stops/RebInspectorNothingStopsBesideItsDocument",
    "test-reb-inspector-stops/RebInspectorTwoSessionsWaitForTheirOwn",
    "test-reb-inspector-stops/RebInspectorWaitingPauseCostIsPrinted",
    "test-reb-inspector-stops/RebInspectorEventBreakpointLeavesAStepAlone",
    "test-reb-inspector-stops/RebInspectorPauseLeavesAnEventBreakpointAlone",
    "test-reb-inspector-stops/RebInspectorWaitingLeavesWasmBreakpointsAlone",
    "test-reb-inspector-stops/RebInspectorAwaitStepGoesWithItsSession",
    "test-reb-inspector-stops/RebInspectorPauseOutlivesAnAwaitBesideIt",
    "test-reb-inspector-stops/RebInspectorOtherTabKeepsItsStops",
    "test-reb-inspector-stops/RebInspectorInstrumentationStaysInItsDocument",
    "test-reb-inspector-stops/RebInspectorPauseAskedForAtAnotherStop",
    "test-reb-inspector-stops/RebInspectorDeactivatingBreakpointsLeavesAPause",
    "test-reb-inspector-stops/RebInspectorPauseAtAThrowIsOneStop",
    "test-reb-inspector-stops/RebInspectorPauseStopsInACallFromALoopBesideIt",
    "test-reb-recording-cost/RebCloneHasNoHashOfItsSource",
    "test-reb-recording-cost/RebCloneOfAHashedObjectIsTheSameToAPage",
    "test-reb-recording-cost/RebHostClonesOfARecordedObjectHaveTheirOwnHash",
    "test-reb-recording-cost/RebHostCallsOfEveryLengthKeepTheirWords",
    "test-reb-recording-cost/RebHostCallsUseTheirRoomAgain",
    "test-reb-recording-cost/RebHostManyCallbacksKeepTheirNumbers",
    "test-reb-recording-cost/RebRecordingSameWordsForEveryRingSize",
    "test-reb-recording-cost/RebRecordingBlobEndsInZeros",
    "test-reb-recording-cost/RebHostCostOfACallAmongManyObjectsIsPrinted",
    "test-reb-js-recording/RebJsBytecodeTableMatchesV8",
    "test-reb-js-recording/RebJsFlagsImplyIgnitionOnly",
    "test-reb-js-recording/RebJsCoverageBitNeedsIgnitionOnly",
    "test-reb-js-recording/RebJsDisabledStateIsStock",
    "test-reb-js-recording/RebJsEveryBytecodeArrayStartsWithTraceEnter",
    "test-reb-js-recording/RebJsEntriesCarryTheirRoute",
    "test-reb-js-recording/RebJsCorpusDecodesToTheRealExecution",
    "test-reb-js-recording/RebJsWideOperandsDecode",
    "test-reb-js-recording/RebJsRandomProgramsDecodeToTheRealExecution",
    "test-reb-js-recording/RebJsTasksAreBracketed",
    "test-reb-js-recording/RebJsRealmsAreNamedWhenTheyChange",
    "test-reb-js-recording/RebJsRecordingCostIsPrinted",
    "test-reb-js-recording/RebJsUncoveredRecordReplacesTheChecks",
    "test-reb-js-recording/RebJsSnapshotCodeIsCompiledAgain",
    "test-reb-js-recording/RebJsNoCodeCacheEntersOrLeavesARecording",
    "test-reb-js-recording/RebJsRealmsWithoutAnIdAreToldApart",
    "test-reb-js-recording/RebJsEveryDecisionSeesBothArms",
    "test-reb-js-recording/RebJsMoreCorpusDecodesToTheRealExecution",
    "test-reb-js-recording/RebJsCrossesIntoWasmAndBack",
    "test-reb-js-recording/RebJsWasmCallsJavaScriptThatCallsWasm",
    "test-reb-js-recording/RebJsWasmCallsJavaScriptThatCallsWasmThatTraps",
    "test-reb-js-recording/RebJsUncoveredClearsOnlyTheJavaScriptBit",
    "test-reb-js-recording/RebJsExtendedRandomProgramsDecodeToTheRealExecution",
    "test-reb-js-recording/RebJsAHundredThousandFunctionsFromEval",
    "test-reb-js-recording/RebJsHugeStringConstantIsRecordedWhole",
    "test-reb-js-recording/RebJsDebuggerBreaksDoNotChangeTheStream",
    "test-reb-js-recording/RebJsReturnsMakeTheCallerOfEveryEntryKnown",
    "test-reb-js-recording/RebJsRandomCallsKeepTheirOrder",
    "test-reb-js-recording/RebJsStackComparisonCatchesAWrongCaller",
    "test-reb-js-recording/RebJsScriptReferenceEncoderIsRight",
    "test-reb-js-recording/RebJsScriptSourceIsInTheStream",
    "test-reb-js-recording/RebJsEvalScriptsAreWrittenOnceEach",
    "test-reb-js-recording/RebJsScriptOfTwoRealmsIsWrittenOnce",
    "test-reb-js-recording/RebJsScriptRecordMistakesAreRefused",
    "test-reb-js-recording/RebJsScriptWithoutSourceSaysSo",
    "test-reb-js-recording/RebJsScriptCostIsPrinted",
    "test-reb-js-recording/RebJsScriptOriginMakesTheStackLines",
    "test-reb-js-recording/RebJsSourceUrlNameFollowsFromTheStream",
    "test-reb-js-recording/RebJsOutsideInputsDoNotDisturbTheControlFlow",
    "test-reb-dispatch/RebDispatchShapesAreRecorded",
    "test-reb-dispatch/RebDispatchWasmBrTableIsRecorded",
    "test-reb-dispatch/RebDispatchWasmCallIndirectIsRecorded",
    "test-reb-dispatch/RebDispatchWasmTailCallIsRecorded",
    "test-reb-host-inputs/RebHostInputsAreOffByDefault",
    "test-reb-host-inputs/RebHostCoverageNeedsTheFlagsThatKeepTheStreamWhole",
    "test-reb-host-inputs/RebHostCallRecordsArgumentsAndResult",
    "test-reb-host-inputs/RebHostEveryKindOfCell",
    "test-reb-host-inputs/RebHostLongStringsAreWholeAndTheLimitIsAValve",
    "test-reb-host-inputs/RebHostResultCarriesItsContent",
    "test-reb-host-inputs/RebHostObjectsThatCrossFromThePageHaveNoContent",
    "test-reb-host-inputs/RebHostNestedEntriesAreTheCallTree",
    "test-reb-host-inputs/RebHostThrowingCallbackAndThrowingEntry",
    "test-reb-host-inputs/RebHostACallThatMayNotRunIsNoEntry",
    "test-reb-host-inputs/RebHostBufferChangedInPlaceIsWrittenWhereItChanged",
    "test-reb-host-inputs/RebHostNewBufferCrossesWithItsBytes",
    "test-reb-host-inputs/RebHostClockAndSeedAreTheSourcesAndAreRecorded",
    "test-reb-host-inputs/RebHostEmbedderSettlesAPromise",
    "test-reb-host-inputs/RebHostRejectingIsAlsoASettle",
    "test-reb-host-inputs/RebHostFunctionTheEmbedderMadeCrossesAsAFunction",
    "test-reb-host-inputs/RebHostWhatTheEmbedderQueuesForThePageIsRecorded",
    "test-reb-host-inputs/RebHostWritesOfTheEmbedderThroughTheApi",
    "test-reb-host-inputs/RebHostReadsThatBringBackAnObjectMakeItAnEntity",
    "test-reb-host-inputs/RebHostTemplateObjectsAndTheirAccessors",
    "test-reb-host-inputs/RebHostEmbedderObjectsWithoutEmbedderFieldsAreHostObjects",
    "test-reb-host-inputs/RebHostWritesToAHostObjectBeforeItCrosses",
    "test-reb-host-inputs/RebHostTheStackOfAHostObjectIsThereWhenItCrosses",
    "test-reb-host-inputs/RebHostEveryWriteToAHostObjectIsThereWhenItCrosses",
    "test-reb-host-inputs/RebHostALazyPropertyOfAnUncrossedObjectIsNotKept",
    "test-reb-host-inputs/RebHostObjectsThatCrossFrozenOrSealedSaySo",
    "test-reb-host-inputs/RebHostTheTextOfAnObjectIsAskedOfItsOwnFunctions",
    "test-reb-host-inputs/RebHostAnUndetectableObjectCrossesByItsClass",
    "test-reb-host-inputs/RebHostCodeGenerationFromStringsIsAskedAndAnswered",
    "test-reb-host-inputs/RebHostRefusedCodeGenerationIsReportedAfterItsQuestion",
    "test-reb-host-inputs/RebHostDynamicImportAndStackTraceFormattingAreAsked",
    "test-reb-host-inputs/RebHostModuleResolutionAndImportMetaAreAsked",
    "test-reb-host-inputs/RebHostReadsOfTheMachineAreRecordedAndAnswerable",
    "test-reb-host-inputs/RebHostWasmImportThatReentersThePage",
    "test-reb-host-inputs/RebHostCostOfACrossing",
    "test-reb-host-inputs/RebHostArrayWithAHugeLengthCostsWhatItHolds",
    "test-reb-host-inputs/RebHostRecordOfMoreThan255WordsIsContinued",
    "test-reb-host-inputs/RebHostWasmMemoryArgumentDefinesItsBufferWithTheCall",
    "test-reb-host-inputs/RebHostCrossingCostDependsOnTheBytesGiven",
    "test-reb-host-inputs/RebHostBufferWithAnotherHolderIsWatchedWhereTheEmbedderWasGiven",
    "test-reb-host-inputs/RebHostObjectOfABufferIsNoOtherHolder",
    "test-reb-host-inputs/RebHostDetachingABufferIsARecord",
    "test-reb-host-inputs/RebHostTerminationDuringACallEndsItsRecord",
    "test-reb-host-inputs/RebHostSurvivesCollectionsBetweenAndDuringCrossings",
    "test-reb-host-inputs/RebHostResizableBufferIsWatchedWhereItIs",
    "test-reb-host-inputs/RebHostMapSetRegExpAndBoxedPrimitivesHaveContent",
    "test-reb-host-inputs/RebHostWhatAnObjectHasBesidesItsContentIsWritten",
    "test-reb-host-inputs/RebHostEachOfTheSevenFlagsBreaksTheCoverageClaim",
    "test-reb-host-inputs/RebHostInterceptedWriteAnswersTrueUnlessTheCallbackSaysNot",
    "test-reb-host-inputs/RebHostAccessChecksAreAskedAndAnswered",
    "test-reb-host-inputs/RebHostAccessCheckOfANewObjectAllocatesNothing",
    "test-reb-host-inputs/RebHostNearHeapLimitAnswerIsRecorded",
    "test-reb-host-inputs/RebHostACrossingWhileTheRecorderWritesIsCounted",
    "test-reb-host-inputs/RebHostStackOverflowIsRecordedWhenTheStackIsNearlyGone",
    "test-reb-host-inputs/RebHostAnObserverAfterTeardownFindsNoPartner",
    "test-reb-host-inputs/RebHostOtherApiFunctionsThatReachThePageAreRecordedByName",
    "test-reb-host-inputs/RebHostCallbackThatRunsInsidePageCodeWritesAsTheEmbedder",
    "test-reb-host-inputs/RebHostSaysWithWhichMessageAnErrorWasMade",
    "test-reb-host-inputs/RebHostReplayOfHandwrittenScenarios",
    "test-reb-host-inputs/RebHostReplayOfRandomPrograms",
    "test-reb-light-recording/RebLightInputsOfAHotLoopAtEachTier",
    "test-reb-light-recording/RebLightInputsOfOtherPathsAtEachTier",
    "test-reb-light-recording/RebLightInputsOfHandwrittenProgramsAtEachTier",
    "test-reb-light-recording/RebLightInputsOfRandomProgramsAtEachTier",
    "test-reb-light-recording/RebLightInputsOfWasmImportsAtEachTier",
    "test-reb-light-recording/RebLightStackOverflowDepthDependsOnTheTier",
    "test-reb-light-recording/RebLightAFullStackInV8IsTheSameCallAtEveryTier",
    "test-reb-light-recording/RebLightReplayNeedsMoreThanEqualInputs",
    "test-reb-light-recording/RebLightSameTextTwiceIsOneScriptOnlyWithoutFlowWords",
    "test-reb-light-recording/RebLightRecordingCostIsPrinted",
    "test-reb-light-recording/RebLightFlagKeepsTheCompilersAndDropsTheFastCalls",
    "test-reb-light-recording/RebLightEachFastCallFlagBreaksTheCoverageClaim",
    "test-reb-light-recording/RebLightLeavesTheFullStreamAsItWas",
    "test-reb-light-recording/RebLightStreamHoldsTheTextsAReplayNeeds",
    "test-reb-light-recording/RebLightPlacesAreThoseOfAFrameWalk",
    "test-reb-light-recording/RebLightCostOfAPlaceIsPrinted",
    "test-reb-light-recording/RebLightAWasmModuleTheEmbedderHandsInIsHeld",
    "test-reb-light-wasm/RebLightWasmBehindAPromiseIsNamedByItsCall",
    "test-reb-light-wasm/RebLightWasmCallsInFlightAreToldApart",
    "test-reb-light-wasm/RebLightWasmStreamingBringsItsBytes",
    "test-reb-light-wasm/RebLightWasmBytesOfAnotherThreadAreCounted",
    "test-reb-light-wasm/RebLightWasmModuleOfAnotherAgentBringsItsBytes",
    "test-reb-light-wasm/RebLightWasmFailuresAreHeld",
    "test-reb-light-wasm/RebLightWasmLargeModuleIsHashedOnce",
    "test-reb-light-wasm/RebLightErrorsBringTheirStack",
    "test-reb-replay-globals/RebReplayFollowsAPageOnAGlobalBuiltFromADump",
    "test-reb-replay-pages/RebReplayPageHearsOfItsUncaughtErrors",
    "test-reb-replay-pages/RebReplayPageWritesItsOwnStacks",
    "test-reb-replay-pages/RebReplayPageGivesOptionsWithGetters",
    "test-reb-replay-pages/RebReplayPageUsesEventsAndImages",
    "test-reb-replay-pages/RebReplayPageIsFollowedByOtherDocuments",
    "test-reb-replay-pages/RebReplayPageHasASecondWindow",
    "test-reb-replay-pages/RebReplayPageWritesThroughAPipe",
    "test-reb-replay-page-objects/RebReplayPageGetsErrorsMadeBefore",
    "test-reb-replay-page-objects/RebReplayPageGetsAReasonWhereItWasNotMade",
    "test-reb-replay-page-objects/RebReplayPageReadsTheFirstLineOfAStack",
    "test-reb-replay-page-objects/RebReplayPageOfAnOlderBrowserReadsAStack",
    "test-reb-replay-page-objects/RebReplayPageOfAnOlderBrowserReadsNoUnknownStack",
    "test-reb-replay-page-objects/RebReplayPageCopiesGettersInside",
    "test-reb-replay-page-objects/RebReplayPageGetsDatesMadeBefore",
    "test-reb-replay-page-objects/RebReplayPageUsesAWatchedList",
    "test-reb-replay-page-objects/RebReplayPageUsesAWindowThatIsNew",
    "test-reb-replay-page-objects/RebReplayPageGivesObjectsOfOneText",
    "test-reb-replay-page-objects/RebReplayPageGetsAnObjectWithAGetter",
    "test-reb-replay-page-objects/RebReplayPageIsMatchedByAnExpression",
    "test-reb-replay-page-objects/RebReplayPageWritesToTheConsole",
    "test-reb-replay-page-objects/RebReplayPageUsesAGetterOfAnotherWindow",
    "test-reb-replay-page-objects/RebReplayPageHasAFrameThatLeaves",
    "test-reb-replay-page-objects/RebReplayPageGivesProxiesOfOneFactory",
    "test-reb-replay-page-objects/RebReplayPageHasAProxyThatIsGuessed",
    "test-reb-replay-page-objects/RebReplayPageIsLeftByAWrongGuess",
    "test-reb-replay-page-objects/RebReplayPageNavigatesWithoutADescription",
    "test-reb-replay-page-objects/RebReplayPageReadsAStreamOfParts",
    "test-reb-replay-page-objects/RebReplayPageHearsAnEventOfAnotherWindow",
    "test-reb-replay-page-objects/RebReplayPageReadsItemsOfAnotherWindow",
    "test-reb-replay-page-objects/RebReplayPageHasHandlersInAnotherWindow",
    "test-reb-replay-page-objects/RebReplayPageReadsWhatIsMadeAtTheFirstRead",
    "test-reb-replay-page-memory/RebReplayPageLetsGoOfMemory",
    "test-reb-replay-page-memory/RebReplayPageSendsAPartOfABuffer",
    "test-reb-replay-page-memory/RebReplayPageGrowsAWasmMemory",
    "test-reb-replay-page-memory/RebReplayPageGetsMappedMemory",
    "test-reb-replay-page-memory/RebReplayPageWaitsWithoutStopping",
    "test-reb-replay-page-memory/RebReplayPageGetsAWasmModule",
    "test-reb-replay-page-memory/RebReplayPageCompilesSeveralAtOnce",
    "test-reb-replay-page-modules/RebReplayPageImportsModulesOfData",
    "test-reb-replay-page-modules/RebReplayPageHasTwoVersionsOfAModule",
    "test-reb-replay-page-refusals/RebReplayPageIsRefusedWithAPromise",
    "test-reb-replay-page-refusals/RebReplayPageCallsMethodsOnOtherObjects",
    "test-reb-replay-page-refusals/RebReplayPageThrowsThroughTheBrowser",
    "test-reb-replay-page-refusals/RebReplayPageIsRefusedLater",
    "test-reb-replay-page-refusals/RebReplayPageHearsOfItsOwnErrors",
    "test-reb-replay-page-refusals/RebReplayPageGivesTheBrowserTooMuch",
    "test-reb-replay-page-refusals/RebReplayPageUsesAWindowOfAnotherSite",
    "test-reb-replay-page-refusals/RebReplayPageUsesAFrameOfAnotherSite",
    "test-reb-full-stack/RebFullStackInAFunctionOfV8",
    "test-reb-full-stack/RebFullStackInAChoice",
    "test-reb-full-stack/RebFullStackInAGrowingList",
    "test-reb-full-stack/RebFullStackMostArguments",
    "test-reb-full-stack/RebFullStackAfterV8CalledThePage",
    "test-reb-full-stack/RebFullStackInThePage",
    "test-reb-full-stack/RebFullStackInAHandler",
    "test-reb-full-stack/RebFullStackOfAnotherBuild",
    "test-reb-full-stack/RebFullStackBeforeTheFormatter",
    "test-reb-full-stack/RebFullStackThroughFunctionsOfV8",
    "test-reb-full-stack/RebFullStackInWebAssembly",
    "test-reb-full-stack/RebRefusedMemoryOfABuffer",
    "test-reb-full-stack/RebRefusedMemoryThatCanGrow",
    "test-reb-replay-page-modules/RebReplayPageHasAModuleThatDoesNotLink",
    "test-reb-replay-page-modules/RebReplayPageHasAModuleThatThrows",
    "test-reb-replay-page-modules/RebReplayPageRunsAModuleInTwoWindows",
    "test-reb-replay-page-modules/RebReplayPageWaitsForAnEarlierWait",
    "test-reb-replay-page-modules/RebReplayPageIsCalledInAMicrotask",
    "test-reb-replay-page-modules/RebReplayPageEndsWhileItWaits",
    "test-reb-replay-page-modules/RebReplayPageGetsWhatAWaitGives",
    "test-reb-replay-values/RebReplayReadsAStackMachineAtEveryDispatch",
    "test-reb-replay-values/RebReplayReadsAHandlerTableMachineAtEveryDispatch",
    "test-reb-replay-values/RebReplayReadsAWasmMachineAtEveryDispatch",
    "test-reb-replay-values/RebReplayJoinsBranchWordsOnlyAcrossBrowserRecords",
    "test-reb-replay-values/RebReplayFollowsEverythingAMachineReaches",
    "test-reb-replay-values/RebReplayFollowsAWasmMachine",
    "test-reb-replay-values/RebReplayEveryWatchHearsOfAWrite",
    "test-reb-replay-values/RebReplayReadsEveryCopyOfAScript",
    "test-reb-replay-values/RebReplayReadsTheOtherFormsOfAMachine",
    "test-reb-replay-values/RebReplayReadsEveryKindOfValue",
    "test-reb-replay-values/RebReplayReadsTheGlobalsOfAWasmMachine",
    "test-reb-replay-values/RebReplayCostOfReadingADispatch",
    "test-reb-wasm-dispatch-skip/RebWasmSkipCountsInsteadOfCalling",
    "test-reb-wasm-dispatch-skip/RebWasmNoSkipCallsEveryTime",
    "test-reb-wasm-dispatch-skip/RebWasmSkipIsOneInstruction",
    "test-reb-wasm-dispatch-skip/RebWasmSkipKeepsTheSameRecords",
    "test-reb-wasm-dispatch-skip/RebWasmSkipReturnCallIndirect",
    "test-reb-wasm-dispatch-skip/RebWasmSkipPreservesLiveValues",
    "test-reb-wasm-dispatch-skip/RebWasmGuestCaptureIsNeverSkipped",
    "test-reb-wasm-dispatch-skip/RebWasmSkipRefusesWrongUse",
    "test-reb-wasm-dispatch-skip/RebWasmSkipIsOneGroup",
    "test-reb-wasm-dispatch-skip/RebWasmSkippedDispatchCostIsPrinted",
    "test-reb-wasm-footprint/RebWasmHostCallsAreCounted",
    "test-reb-wasm-footprint/RebWasmHostCallsAcrossJavaScript",
    "test-reb-wasm-footprint/RebWasmProbesOffEmitNothing",
    "test-reb-wasm-footprint/RebWasmEntryCostIsPrinted",
    "test-reb-wasm-footprint/RebWasmFarApartInstructionsKeepTheirSkips",
    "test-reb-wasm-footprint/RebWasmGroupCostIsPrinted",
    "test-reb-wasm-flow/RebWasmSiteIf",
    "test-reb-wasm-flow/RebWasmSiteBrIf",
    "test-reb-wasm-flow/RebWasmSiteBrLoop",
    "test-reb-wasm-flow/RebWasmSiteLoopEndJs",
    "test-reb-wasm-flow/RebWasmSiteBrTable",
    "test-reb-wasm-flow/RebWasmSiteBrTableWide",
    "test-reb-wasm-flow/RebWasmSiteCallReturn",
    "test-reb-wasm-flow/RebWasmSiteCallIndirect",
    "test-reb-wasm-flow/RebWasmSiteTailCalls",
    "test-reb-wasm-flow/RebWasmSiteTailLoop",
    "test-reb-wasm-flow/RebWasmSiteTermPrologue",
    "test-reb-wasm-flow/RebWasmSiteTermLoopEntry",
    "test-reb-wasm-flow/RebWasmSiteTryTableHostThrow",
    "test-reb-wasm-flow/RebWasmSiteTryTableClauses",
    "test-reb-wasm-flow/RebWasmSiteThrowUnwind",
    "test-reb-wasm-flow/RebWasmSiteTraps",
    "test-reb-wasm-flow/RebWasmSiteHostReentry",
    "test-reb-wasm-flow/RebWasmSiteHostThrow",
    "test-reb-wasm-flow/RebWasmSiteInstances",
    "test-reb-wasm-flow/RebWasmSiteManyImports",
    "test-reb-wasm-flow/RebWasmSiteStackOverflow",
    "test-reb-wasm-flow/RebWasmSiteStackOverflowLoop",
    "test-reb-wasm-flow/RebWasmWordBoundaries",
    "test-reb-wasm-flow/RebWasmLandingWidths",
    "test-reb-wasm-flow/RebWasmLegacyExceptions",
    "test-reb-wasm-flow/RebWasmCallRef",
    "test-reb-wasm-flow/RebWasmBrOnNull",
    "test-reb-wasm-flow/RebWasmBrOnCast",
    "test-reb-wasm-flow/RebWasmMultiValue",
    "test-reb-wasm-flow/RebWasmRandomModules",
    "test-reb-wasm-flow/RebWasmCoverageFollowsTheTiers",
    "test-reb-wasm-flow/RebWasmStreamBeginSaysWasmIsCovered",
    "test-reb-wasm-flow/RebWasmSha256",
    "test-reb-wasm-flow/RebWasmTwoIsolatesShareAModule",
    "test-reb-wasm-flow/RebWasmOptimizedJavaScriptStillRecords",
    "test-reb-wasm-flow/RebWasmJspiSuspendAndResume",
    "test-reb-wasm-flow/RebWasmDisabledStateGeneratesTheSameCode",
    "test-reb-wasm-flow/RebWasmOverhead",
    "test-reb-wasm-flow/RebWasmSiteBigFrames",
    "test-reb-wasm-flow/RebWasmSiteBrTableExtremeIndex",
    "test-reb-wasm-flow/RebWasmSiteFunctionLabel",
    "test-reb-wasm-flow/RebWasmSiteStartReenters",
    "test-reb-wasm-flow/RebWasmSiteRefBranches",
    "test-reb-wasm-flow/RebWasmSiteRefStaticBranches",
    "test-reb-wasm-flow/RebWasmSiteRefStaticLoops",
    "test-reb-wasm-flow/RebWasmSiteCallRef",
    "test-reb-wasm-flow/RebWasmSiteCalleeOtherInstance",
    "test-reb-wasm-flow/RebWasmSiteCatchRefThrowRef",
    "test-reb-wasm-flow/RebWasmLegacyNest",
    "test-reb-wasm-flow/RebWasmLiveValuesAcrossCalls",
    "test-reb-wasm-flow/RebWasmMemoryGrowRefused",
    "test-reb-wasm-flow/RebWasmAtomicWaitTerminated",
    "test-reb-wasm-flow/RebWasmAtomicWaitEndedByAnotherThread",
    "test-reb-wasm-flow/RebWasmFunctionAboveOneMebibyte",
    "test-reb-wasm-flow/RebWasmJspiTrapUnwindsItsStack",
    "test-reb-wasm-flow/RebWasmJspiThrowUnwindsItsStack",
    "test-reb-wasm-flow/RebWasmJspiSuspendThenThrow",
    "test-reb-wasm-flow/RebWasmSiteTailHostReenter",
    "test-reb-wasm-flow/RebWasmSiteTailHostReenterJs",
    "test-reb-wasm-flow/RebWasmSiteTailHostIndirectReenter",
    "test-reb-wasm-flow/RebWasmSiteTailHostUnderWasm",
    "test-reb-wasm-flow/RebWasmJspiBasic",
    "test-reb-wasm-flow/RebWasmJspiNotAPromise",
    "test-reb-wasm-flow/RebWasmJspiFrames",
    "test-reb-wasm-flow/RebWasmJspiFromWasm",
    "test-reb-wasm-flow/RebWasmJspiOutOfOrder",
    "test-reb-wasm-flow/RebWasmJspiStartedAfterResume",
    "test-reb-wasm-flow/RebWasmJspiReject",
    "test-reb-wasm-flow/RebWasmJspiTailBeforeSuspend",
    "test-reb-wasm-flow/RebWasmJspiTailToSuspending",
    "test-reb-wasm-flow/RebWasmJspiRefused",
    "test-reb-wasm-flow/RebWasmJspiResumeUnderWasm",
    "test-reb-wasm-flow/RebWasmJspiResumeUnderWasmTrap",
    "test-reb-wasm-flow/RebWasmJspiJavaScriptBetween",
    "test-reb-wasm-flow/RebWasmJspiTerminateStart",
    "test-reb-wasm-flow/RebWasmJspiTerminateResumed",
]


def gn_arguments(v8_target_cpu, clang_base):
    """GN arguments of the standalone profile for one generated-code target.

    Temporal alone pulls Rust into this standalone build; guest capture and
    the public QuickJS fixture do not use the Temporal API. V8 15.7 generates
    instance types with metagen, which needs the prebuilt libclang GCS package
    this job never fetches; V8 keeps the Torque path behind
    v8_use_metagen=false for its transition. Brave builds with metagen, so
    this profile differs there.
    """
    if v8_target_cpu not in V8_TARGET_CPUS:
        raise ValueError("Unsupported V8 target: " + v8_target_cpu)
    return " ".join((
        'is_debug=false', 'is_component_build=false', 'symbol_level=0',
        'is_clang=true', 'use_lld=true',
        'clang_use_chrome_plugins=false', 'clang_version="23"',
        'clang_base_path=' + json.dumps(str(clang_base)), 'use_custom_libcxx=true', 'use_sysroot=false',
        'use_custom_libcxx_for_host=true', 'v8_enable_sandbox=true',
        'enable_rust=false', 'v8_enable_temporal_support=false', 'v8_use_metagen=false',
        'use_remoteexec=false', 'treat_warnings_as_errors=true',
        # A V8 target other than the x64 host is what selects the simulator.
        'target_cpu="x64"', 'v8_target_cpu=' + json.dumps(v8_target_cpu), 'v8_enable_i18n_support=false',
        'v8_use_external_startup_data=false', 'v8_dcheck_always_on=true',
    ))


# This profile builds without ICU, so the branches under V8_INTL_SUPPORT would
# never compile. These objects have one, and are compiled again with ICU on
# (the headers come with the V8 checkout; no ICU library is linked).
INTL_OBJECTS = ("obj/v8_base_without_compiler/reb-host-inputs.o", "obj/reb_replay/session.o")


def intl_gn_arguments(gn_args):
    """The standalone arguments with ICU switched on."""
    if gn_args.count("v8_enable_i18n_support=false") != 1:
        raise ValueError("The standalone profile no longer switches ICU off")
    return gn_args.replace("v8_enable_i18n_support=false", "v8_enable_i18n_support=true")


# The release browser is built without debug checks (dcheck_always_on=false),
# where a variable used only inside a DCHECK is an error and a DCHECK's
# expression is never evaluated. The tests run with the checks on, so every
# source a V8 patch touches is also compiled with them off, and with ICU and
# Temporal on as the browser has them. The compiler is the browser's too: only
# Chromium's Clang has the plugins whose rules the browser build enforces, such as
# that a stack-allocated class is no field of one that is not. Objects only:
# nothing of V8 is linked or run.
CHROMIUM_CLANG = "third_party/llvm-build/Release+Asserts"
CHROMIUM_CLANG_BUCKET = "https://commondatastorage.googleapis.com/chromium-browser-clang/"
PLUGINS = "-Xclang -add-plugin -Xclang find-bad-constructs"
# In the working folder, beside the checkout and not in it. GN names a file by its
# path from here, and the plugins tell V8's files from Chromium's own by a folder
# called v8 in that name: ../../v8/src/api/api.cc, as in the browser build. From
# v8/out it would be ../../src/api/api.cc, and they would hold V8's own headers to
# Chromium's style.
RELEASE_OUTPUT = "out/native-release"


def release_gn_arguments(gn_args):
    """The standalone arguments as the release browser builds its objects."""
    # Without these two, //build takes the compiler at CHROMIUM_CLANG, and checks
    # that it is the one this revision of V8 pins.
    release, count = re.subn(r'clang_version="\d+" clang_base_path="[^"]+" ', "", intl_gn_arguments(gn_args))
    if count != 1:
        raise ValueError("The standalone profile no longer names its compiler")
    for off, on in (("v8_dcheck_always_on=true", "v8_dcheck_always_on=false"),
                    ("clang_use_chrome_plugins=false", "clang_use_chrome_plugins=true"),
                    ("v8_enable_temporal_support=false", "v8_enable_temporal_support=true")):
        if release.count(off) != 1:
            raise ValueError("The standalone profile no longer sets " + off)
        release = release.replace(off, on)
    return release


def chromium_clang(deps):
    """Chromium's Clang for this Linux host, as V8's DEPS pins it: its address, its
    SHA-256 and its size."""
    for statement in ast.parse(deps).body:
        if not isinstance(statement, ast.Assign) or not isinstance(statement.value, ast.Dict) or \
                not any(isinstance(target, ast.Name) and target.id == "deps" for target in statement.targets):
            continue
        for key, value in zip(statement.value.keys, statement.value.values):
            if isinstance(key, ast.Constant) and key.value == CHROMIUM_CLANG:
                pinned = ast.literal_eval(value)
                found = [one for one in pinned["objects"]
                         if re.fullmatch(r"Linux_x64/clang-llvmorg-[\w-]+\.tar\.xz", one["object_name"])]
                if pinned["bucket"] != CHROMIUM_CLANG_BUCKET.split("/")[-2] or len(found) != 1 or \
                        not re.fullmatch(r"[0-9a-f]{64}", found[0]["sha256sum"]):
                    break
                return CHROMIUM_CLANG_BUCKET + found[0]["object_name"], found[0]["sha256sum"], found[0]["size_bytes"]
    raise ValueError("V8's DEPS no longer pins one Clang for Linux")


def native_llvm():
    """tools/install-native-llvm.py, whose download goes on where a connection broke."""
    spec = importlib.util.spec_from_file_location("install_native_llvm", ROOT / "tools/install-native-llvm.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def temporal_headers_only(crate):
    """The BUILD.gn of Temporal's Rust crate without the Rust library.

    The library needs Chromium's Rust toolchain, which this job never fetches,
    but only a link needs the library. An object needs the crate's C++ headers,
    which are in the checkout and stay on the include path.
    """
    changed, count = re.subn(
        r'^  public_deps = \[ "//third_party/rust/temporal_capi/v\w+:lib" \]\n', "", crate, flags=re.M)
    if count != 1 or "temporal_capi_include_dirs" not in changed:
        raise ValueError("The temporal_capi group no longer names one library and its headers")
    return changed


def with_plugins(settings):
    """V8's gni/v8.gni without the lines that take the plugins from V8's targets.

    V8 leaves them out when it is built alone, whatever the arguments say. In
    Chromium's build, which the browser's is, it keeps them.
    """
    changed, count = re.subn(
        r'^if \(!build_with_chromium && is_clang\) \{\n'
        r'  v8_remove_configs \+= \[ "//build/config/clang:find_bad_constructs" \]\n\}\n', "", settings, flags=re.M)
    if count != 1 or "find_bad_constructs" in changed:
        raise ValueError("V8 no longer takes the plugins from its targets in one place")
    return changed


# Patched folders the browser build leaves out: V8's tests, and the Wasm
# interpreter (DrumBrake), which only v8_enable_drumbrake=true compiles.
NOT_IN_BROWSER = ("test/", "src/wasm/interpreter/")


def release_sources(patches):
    """The sources the patches compile into the browser's V8. Headers have no
    object of their own."""
    touched = set()
    for patch in patches:
        touched.update(re.findall(r"^diff --git a/\S+ b/(\S+)$", patch, flags=re.M))
    return sorted(path for path in touched
                  if path.endswith((".cc", ".tq")) and not path.startswith(NOT_IN_BROWSER))


def not_named_as_v8(entry, v8):
    """What a command reads from the checkout by a name without a folder called v8."""
    folders = [argument[2:] for argument in shlex.split(entry["command"]) if argument.startswith("-I")]
    return [name for name in (entry["file"], *folders) if "/v8/" not in f"/{name}/" and
            Path(os.path.normpath(os.path.join(entry["directory"], name))).is_relative_to(v8)]


def release_objects(sources, compdb, v8):
    """Every object that `ninja -t compdb` says is compiled from one of sources.

    A Torque source compiles through the C++ generated from it. A source that
    no object comes from would go unchecked without a word, so it is an error,
    as is a command that still switches debug checks on, has no plugin, or names
    V8's files so that the plugins take them for Chromium's own.
    """
    objects, found = set(), set()
    for entry in compdb:
        output = entry.get("output", "")
        if not output.endswith(".o"):
            continue
        compiled = os.path.normpath(os.path.join(entry["directory"], entry["file"]))
        for source in sources:
            if source.endswith(".tq"):
                generated = tuple(f"/torque-generated/{source[:-3]}-tq{kind}.cc" for kind in ("", "-csa"))
                matches = compiled.endswith(generated)
            else:
                matches = compiled == os.path.join(v8, source)
            if matches:
                if re.search(r"(?<!\S)-D(?:DEBUG|DCHECK_ALWAYS_ON)(?![\w])", entry["command"]):
                    raise ValueError("Debug checks are still on for " + source)
                if PLUGINS not in entry["command"]:
                    raise ValueError("Chromium's plugins do not check " + source)
                unnamed = not_named_as_v8(entry, v8)
                if unnamed:
                    raise ValueError(
                        f"Chromium's plugins would take V8's files for Chromium's own in {source}: {unnamed[0]}")
                objects.add(output)
                found.add(source)
    missing = sorted(set(sources) - found)
    if missing:
        raise ValueError("Patched sources that no object is compiled from: " + ", ".join(missing))
    return sorted(objects)


def run_tests(tests, run_one, record):
    """Run every test, so one job reports all that fail and not only the first."""
    failed = []
    for test in tests:
        try:
            run_one(test)
        except subprocess.CalledProcessError:
            failed.append(test)
            record(test, "failed")
        else:
            record(test, "passed")
    if failed:
        raise RuntimeError("Failed tests: " + ", ".join(failed))


def cctest_name(name):
    """Bare names are Wasm runner tests; others already name their cctest file."""
    return name if "/" in name else "test-run-wasm/" + name


def split_patch(text):
    """Return all C++ hunks and standalone-compatible GN hunks without fuzz."""
    source, build, omitted = [], [], []
    for part in re.split(r"(?=^diff --git )", text, flags=re.M):
        if not part.strip():
            continue
        if not part.startswith("diff --git a/BUILD.gn b/BUILD.gn\n"):
            source.append(part)
            continue
        prefix, *hunks = re.split(r"(?=^@@ )", part, flags=re.M)
        retained = []
        for hunk in hunks:
            if "brave/" in hunk or "brave_" in hunk:
                changed = [line for line in hunk.splitlines() if line[:1] in ("+", "-")]
                if any("include/v8-" in line for line in changed):
                    raise ValueError("Mixed production header and Brave-only hunk needs review")
                omitted.append(hashlib.sha256(hunk.encode()).hexdigest())
            else:
                retained.append(hunk)
        if retained:
            build.append(prefix + "".join(retained))
    return "".join(source), "".join(build), omitted


def binary_dependencies(deps):
    """Read literal dependency kinds without executing the DEPS file."""
    for statement in ast.parse(deps).body:
        if not isinstance(statement, ast.Assign) or not any(
            isinstance(target, ast.Name) and target.id == "deps" for target in statement.targets
        ):
            continue
        if not isinstance(statement.value, ast.Dict):
            raise ValueError("Unsupported DEPS shape")
        excluded = {}
        for key, value in zip(statement.value.keys, statement.value.values):
            if not isinstance(key, ast.Constant) or not isinstance(key.value, str):
                raise ValueError("Nonliteral dependency path")
            if not isinstance(value, ast.Dict):
                continue
            for field, kind in zip(value.keys, value.values):
                if isinstance(field, ast.Constant) and field.value == "dep_type":
                    if isinstance(kind, ast.Constant) and kind.value in ("gcs", "cipd"):
                        excluded["v8/" + key.value] = None
        return excluded
    raise ValueError("Missing DEPS dictionary")


# Chromium's //build adds these for a newer Clang than the pinned release.
# Each only disables a warning Clang 23 does not have, so dropping it changes
# no diagnostic, while passing it fails -Werror as an unknown warning option.
DROPPED_COMPILER_FLAGS = ("-Wno-stringop-overread",)
COMPILER_DRIVERS = ("clang", "clang++")


def compiler_wrapper(real):
    """A driver that drops DROPPED_COMPILER_FLAGS; it names the real binary's
    digest so a content-checked compiler cache still sees compiler changes."""
    digest = hashlib.sha256(real.resolve().read_bytes()).hexdigest()
    patterns = "|".join(DROPPED_COMPILER_FLAGS)
    return (
        "#!/bin/sh\n"
        f"# Standalone V8 profile driver for {real} (sha256 {digest}).\n"
        "for argument do\n"
        "  shift\n"
        f"  case \"$argument\" in {patterns}) ;; *) set -- \"$@\" \"$argument\" ;; esac\n"
        "done\n"
        f"exec {shlex.quote(str(real))} \"$@\"\n"
    )


def create_clang_toolchain_view(destination, system_base, resource_dir, builtins):
    """Expose the real distro archive at Chromium's expected x64 runtime path."""
    if not builtins.is_file() or not (resource_dir / "include").is_dir():
        raise ValueError("Missing real Clang runtime archive or resource headers")
    if builtins.read_bytes()[:8] != b"!<arch>\n":
        raise ValueError("Compiler-reported builtins must be a real archive")
    destination.mkdir()
    bin_view = destination / "bin"
    bin_view.mkdir()
    for tool in (system_base / "bin").iterdir():
        if tool.name not in COMPILER_DRIVERS:
            (bin_view / tool.name).symlink_to(tool)
    for name in COMPILER_DRIVERS:
        driver = bin_view / name
        driver.write_text(compiler_wrapper(system_base / "bin" / name))
        driver.chmod(0o755)
    resource_view = destination / "lib/clang/23"
    runtime_view = resource_view / "lib/x86_64-unknown-linux-gnu"
    runtime_view.mkdir(parents=True)
    (resource_view / "include").symlink_to(resource_dir / "include", target_is_directory=True)
    (runtime_view / "libclang_rt.builtins.a").symlink_to(builtins)
    return destination


def check_run_tests():
    """A failing test never hides the tests after it, and never passes."""
    outcomes, ran = {}, []

    def run_one(test):
        ran.append(test)
        if test.startswith("bad"):
            raise subprocess.CalledProcessError(1, test)

    run_tests(["good"], run_one, outcomes.__setitem__)
    try:
        run_tests(["bad-1", "good", "bad-2"], run_one, outcomes.__setitem__)
    except RuntimeError as error:
        assert str(error) == "Failed tests: bad-1, bad-2"
    else:
        raise AssertionError("Failing tests were reported as passed")
    assert ran == ["good", "bad-1", "good", "bad-2"]
    assert outcomes == {"good": "passed", "bad-1": "failed", "bad-2": "failed"}


REPLAY_PATCH = ROOT / "browser/integration/brave/patches/v8/0039-replay-a-recording-offline.patch"


def check_every_listed_test_file_runs():
    """A cctest that a patch adds and no list names never runs in CI."""
    # A later patch may add tests to a file an earlier one made.
    for patch_names, test_file, least in (
        (("0031-record-outside-inputs.patch", "0042-name-wrappers-as-host-objects.patch",
          "0044-name-wasm-modules-in-light-recordings.patch", "0046-play-what-pages-of-real-sites-do.patch",
          "0050-fix-recording-in-a-real-browser.patch",
          "0051-write-what-an-object-has-besides-its-content.patch",
          "0053-replay-what-ordinary-pages-do.patch", "0055-read-objects-in-pages.patch"),
         "test-reb-host-inputs", 45),
        (("0032-record-interpreter-shapes.patch",), "test-reb-dispatch", 3),
        (("0033-read-values-during-a-replay.patch", "0048-follow-what-a-dispatcher-reaches.patch",
          "0052-read-each-value-as-what-it-is.patch"), "test-reb-replay-values", 11),
        (("0034-observe-the-read-that-picks-a-handler.patch",), "test-reb-js-dispatch-reads", 6),
        (("0035-measure-recording-inputs-alone.patch", "0038-record-inputs-alone-by-flag.patch",
          "0042-name-wrappers-as-host-objects.patch",
          "0044-name-wasm-modules-in-light-recordings.patch",
          "0054-say-where-stack-and-memory-ran-out.patch"), "test-reb-light-recording", 15),
        (("0044-name-wasm-modules-in-light-recordings.patch",), "test-reb-light-wasm", 7),
        (("0036-replay-a-page-on-a-global-from-a-dump.patch",), "test-reb-replay-globals", 1),
        (("0053-replay-what-ordinary-pages-do.patch",), "test-reb-replay-pages", 5),
        (("0053-replay-what-ordinary-pages-do.patch",), "test-reb-replay-page-objects", 16),
        (("0053-replay-what-ordinary-pages-do.patch",), "test-reb-replay-page-memory", 2),
        (("0053-replay-what-ordinary-pages-do.patch",), "test-reb-replay-page-refusals", 7),
        (("0054-say-where-stack-and-memory-ran-out.patch",), "test-reb-full-stack", 12),
        (("0040-observe-dispatch-in-worker-isolates.patch",
          "0047-report-sites-when-a-configuration-arrives.patch"), "test-reb-js-dispatch-workers", 6),
        (("0037-skip-refused-wasm-dispatch.patch", "0041-shrink-wasm-capture-footprint.patch"),
         "wasm/test-reb-wasm-dispatch-skip", 8),
        (("0041-shrink-wasm-capture-footprint.patch",), "wasm/test-reb-wasm-footprint", 5),
        (("0049-record-calls-at-one-cost-for-every-element.patch",), "test-reb-recording-cost", 8),
        (("0055-read-objects-in-pages.patch",), "test-reb-inspector-pages", 11),
        (("0055-read-objects-in-pages.patch",), "test-reb-inspector-stops", 20),
    ):
        written = set()
        for patch_name in patch_names:
            patch = (ROOT / "browser/integration/brave/patches/v8" / patch_name).read_text()
            start = patch.index(f"diff --git a/test/cctest/{test_file}.cc")
            end = patch.find("\ndiff --git ", start + 1)
            section = patch[start:end if end >= 0 else len(patch)]
            named = {
                sign: set(re.findall(
                    rf"^\{sign}(?:UNINITIALIZED_TEST|TEST)\((\w+)\)", section, flags=re.M))
                for sign in "+-"
            }
            written = (written - named["-"]) | named["+"]
        assert len(written) > least, written
        # The replay patch takes tests of these files away, which the replay
        # program's own check has, and adds some.
        later = REPLAY_PATCH.read_text()
        start = later.find(f"diff --git a/test/cctest/{test_file}.cc")
        if start >= 0:
            end = later.find("\ndiff --git ", start + 1)
            later = later[start:end if end >= 0 else len(later)]
            for sign, change in (("-", written.discard), ("+", written.add)):
                for name in re.findall(rf"^\{sign}(?:UNINITIALIZED_TEST|TEST)\((\w+)\)", later, flags=re.M):
                    change(name)
        listed = {name.split("/", 1)[1] for name in TEST_NAMES if name.startswith(Path(test_file).name + "/")}
        assert written == listed, (sorted(written - listed), sorted(listed - written))


def check_gn_arguments():
    """Only the generated-code target differs between the two jobs."""
    x64, arm64 = (gn_arguments(cpu, Path("/clang")).split(" ") for cpu in V8_TARGET_CPUS)
    assert 'target_cpu="x64"' in x64 and 'target_cpu="x64"' in arm64
    assert [pair for pair in zip(x64, arm64) if pair[0] != pair[1]] == [
        ('v8_target_cpu="x64"', 'v8_target_cpu="arm64"')]
    intl = intl_gn_arguments(" ".join(x64)).split(" ")
    assert [pair for pair in zip(x64, intl) if pair[0] != pair[1]] == [
        ("v8_enable_i18n_support=false", "v8_enable_i18n_support=true")]
    try:
        gn_arguments("arm", Path("/clang"))
    except ValueError:
        return
    raise AssertionError("An unknown V8 target was accepted")


def check_release_objects():
    """Every patched source is compiled without debug checks, or the check fails."""
    arguments = gn_arguments("arm64", Path("/clang"))
    release = release_gn_arguments(arguments).split(" ")
    assert callable(native_llvm().download)
    named = [argument for argument in arguments.split(" ")
             if not argument.startswith(("clang_version=", "clang_base_path="))]
    assert len(named) == len(release) == len(arguments.split(" ")) - 2
    assert [pair for pair in zip(named, release) if pair[0] != pair[1]] == [
        ("clang_use_chrome_plugins=false", "clang_use_chrome_plugins=true"),
        ("v8_enable_temporal_support=false", "v8_enable_temporal_support=true"),
        ("v8_enable_i18n_support=false", "v8_enable_i18n_support=true"),
        ("v8_dcheck_always_on=true", "v8_dcheck_always_on=false")]
    pinned = "deps = {\n  'a': 'b',\n  '%s': {'dep_type': 'gcs', 'bucket': 'chromium-browser-clang', 'objects': [%s]}}"
    clang = "{'object_name': 'Linux_x64/%s.tar.xz', 'sha256sum': '" + "a" * 64 + "', 'size_bytes': 5},"
    others = clang % "clang-tidy-llvmorg-24-init-1-gab-1" + clang % "clangd-llvmorg-24-init-1-gab-1"
    one = clang % "clang-llvmorg-24-init-1-gab-1"
    assert chromium_clang(pinned % (CHROMIUM_CLANG, others + one)) == (
        CHROMIUM_CLANG_BUCKET + "Linux_x64/clang-llvmorg-24-init-1-gab-1.tar.xz", "a" * 64, 5)
    for changed in (pinned % (CHROMIUM_CLANG, others), pinned % (CHROMIUM_CLANG, one + one), pinned % ("c", one)):
        try:
            chromium_clang(changed)
        except ValueError:
            continue
        raise AssertionError("A changed pin of Clang was accepted")
    group = 'group("temporal_capi") {\n  public_configs = [ ":temporal_capi_include_dirs" ]\n%s}\n'
    library = '  public_deps = [ "//third_party/rust/temporal_capi/v0_2:lib" ]\n'
    assert temporal_headers_only(group % library) == group % ""
    for changed in (group % "", group % (library * 2), library):
        try:
            temporal_headers_only(changed)
        except ValueError:
            continue
        raise AssertionError("A changed Temporal dependency was accepted")
    settings = "if (x) {\n}\n\n%s\n# All templates\n"
    taken = ("if (!build_with_chromium && is_clang) {\n"
             '  v8_remove_configs += [ "//build/config/clang:find_bad_constructs" ]\n}\n')
    assert with_plugins(settings % taken) == settings % ""
    for changed in (settings % "", settings % (taken * 2), settings % taken.replace("is_clang", "is_clang && x"),
                    settings % (taken + 'x = [ "//build/config/clang:find_bad_constructs" ]\n')):
        try:
            with_plugins(changed)
        except ValueError:
            continue
        raise AssertionError("A changed place that takes the plugins was accepted")
    patch = "".join(f"diff --git a/{path} b/{path}\n" for path in (
        "src/api/api.cc", "src/api/api.h", "src/builtins/math.tq", "src/wasm/interpreter/wasm-interpreter.cc",
        "test/cctest/test-api.cc", "BUILD.gn"))
    sources = release_sources([patch, patch])
    assert sources == ["src/api/api.cc", "src/builtins/math.tq"], sources

    def entry(file, output, flags="-DNDEBUG " + PLUGINS, folder=RELEASE_OUTPUT):
        def named(path):  # As GN does it, from the output folder.
            return os.path.relpath("/work/v8/" + path, "/work/" + folder)
        file = file if file.startswith("gen/") else named(file)
        return {"directory": "/work/" + folder, "file": file, "output": output,
                "command": f"clang++ {flags} -I{named('')} -Igen -I{named('include')} -c {file} -o {output}"}

    api, math = "src/api/api.cc", "gen/torque-generated/src/builtins/math-tq-csa.cc"
    compdb = [
        entry(api, "obj/v8_base/api.o"),
        entry(api, "obj/other/api.o"),
        entry(math, "obj/torque/math-tq-csa.o"),
        entry("src/api/api-arguments.cc", "obj/v8_base/api-arguments.o"),
        entry(api, "obj/stamp"),
    ]
    assert " -I../../v8 -Igen -I../../v8/include -c ../../v8/src/api/api.cc " in compdb[0]["command"], compdb[0]
    assert release_objects(sources, compdb, "/work/v8") == [
        "obj/other/api.o", "obj/torque/math-tq-csa.o", "obj/v8_base/api.o"]
    inside = "v8/out/native-release"
    for reason, bad_sources, bad_compdb in (
        ("no object is compiled from: src/gone.cc", sources + ["src/gone.cc"], compdb),
        ("still on for src/api", sources, compdb + [entry(api, "obj/debug/api.o", "-DDEBUG " + PLUGINS)]),
        ("still on for src/api", sources, [entry(api, "obj/api.o", "-DDCHECK_ALWAYS_ON=1 " + PLUGINS)]),
        ("do not check src/api", sources, compdb + [entry(api, "obj/plain/api.o", "-DNDEBUG")]),
        ("own in src/api/api.cc: ../../src/api/api.cc", sources, [entry(api, "obj/api.o", folder=inside)]),
        ("own in src/builtins/math.tq: ", sources, [entry(math, "obj/math-tq-csa.o", folder=inside)]),
    ):
        try:
            release_objects(bad_sources, bad_compdb, "/work/v8")
        except ValueError as refusal:
            assert reason in str(refusal), refusal
            continue
        raise AssertionError("An unchecked source was accepted: " + reason)


def self_test():
    check_run_tests()
    check_every_listed_test_file_runs()
    check_gn_arguments()
    check_release_objects()
    patches = sorted((ROOT / "browser/integration/brave/patches/v8").glob("*.patch"))
    assert patches
    for patch in patches:
        original = patch.read_text()
        source, build, omitted = split_patch(original)
        original_source = "".join(
            part for part in re.split(r"(?=^diff --git )", original, flags=re.M)
            if part.strip() and not part.startswith("diff --git a/BUILD.gn b/BUILD.gn\n")
        )
        assert source == original_source, patch
        assert "brave/" not in build and "brave_" not in build, patch
        assert len(omitted) <= 8, patch
    assert cctest_name("RebNativeBrTableRuntimeDispatch") == "test-run-wasm/RebNativeBrTableRuntimeDispatch"
    assert cctest_name("test-api/RebNativeJsDispatchSelectorKinds") == "test-api/RebNativeJsDispatchSelectorKinds"
    assert len({cctest_name(name) for name in TEST_NAMES}) == len(TEST_NAMES)
    assert all(re.fullmatch(r"(?:[a-z0-9-]+/)?Reb[A-Za-z0-9]+", name) for name in TEST_NAMES)
    v8_patches = ROOT / "browser/integration/brave/patches/v8"
    chromium_patches = ROOT / "browser/integration/brave/patches/chromium"
    scope_patch = (v8_patches / "0014-report-wasm-dispatch-scope-gaps.patch").read_text()
    for name in (
        "RebNativeBrTableLeftLiftoff",
        "RebNativeBrTableFlagOffTurbofanHasNoScopeGap",
        "RebNativeBrTableJitlessUnsupported",
        "RebNativeBrTableJitlessFlagOffHasNoScopeGap",
    ):
        assert f"TEST({name})" in scope_patch, name
        assert name in TEST_NAMES
    # Each hook of the compiled script and module bytes records has a test the
    # patch adds, so a hook without one fails here instead of in a long build.
    records = (v8_patches / "0027-record-failed-compiles-and-every-wasm-module.patch").read_text()
    for name, declaration in (
        ("RebNativeCompiledScriptSyntaxErrors", "TEST(RebNativeCompiledScriptSyntaxErrors)"),
        ("RebNativeCompiledScriptStreamingSyntaxError", "TEST(RebNativeCompiledScriptStreamingSyntaxError)"),
        ("RebNativeCompiledScriptBlockedByCodeGenerationPolicy",
         "TEST(RebNativeCompiledScriptBlockedByCodeGenerationPolicy)"),
        ("RebNativeCompiledScriptLoneSurrogateSource", "TEST(RebNativeCompiledScriptLoneSurrogateSource)"),
        ("RebNativeCompiledScriptInlineModuleAndHandlerAttribute",
         "TEST(RebNativeCompiledScriptInlineModuleAndHandlerAttribute)"),
        ("RebNativeCompiledScriptFailuresDisabledRunNothing",
         "TEST(RebNativeCompiledScriptFailuresDisabledRunNothing)"),
        ("RebNativeCompiledScriptCrossRealmSyntaxError",
         "TEST(RebNativeCompiledScriptCrossRealmSyntaxError)"),
        ("RebNativeWasmBytesJavaScriptApi", "TEST(RebNativeWasmBytesJavaScriptApi)"),
        ("RebNativeWasmBytesInvalidBytesAreRecorded", "TEST(RebNativeWasmBytesInvalidBytesAreRecorded)"),
        ("RebNativeWasmBytesRefusedByThePolicyAreRecorded",
         "TEST(RebNativeWasmBytesRefusedByThePolicyAreRecorded)"),
        ("RebNativeWasmBytesRefusedBeforeTheyAreReadAreRecorded",
         "TEST(RebNativeWasmBytesRefusedBeforeTheyAreReadAreRecorded)"),
        ("RebNativeWasmBytesValidateIsRecorded", "TEST(RebNativeWasmBytesValidateIsRecorded)"),
        ("RebNativeWasmBytesDisabledReportsNothing", "TEST(RebNativeWasmBytesDisabledReportsNothing)"),
        ("RebNativeWasmBytesEmbedderCompile", "TEST(RebNativeWasmBytesEmbedderCompile)"),
        ("RebNativeWasmBytesNeedNoCallback", "TEST(RebNativeWasmBytesNeedNoCallback)"),
        ("RebNativeWasmBytesImported", "TEST(RebNativeWasmBytesImported)"),
        ("RebNativeWasmBytesDeserialized", "TEST(RebNativeWasmBytesDeserialized)"),
        ("RebNativeWasmBytesStreaming", "TEST_WITH_PLATFORM(RebNativeWasmBytesStreaming, MockPlatform)"),
        ("RebNativeWasmBytesStreamingInvalid",
         "TEST_WITH_PLATFORM(RebNativeWasmBytesStreamingInvalid, MockPlatform)"),
        ("RebNativeWasmBytesStreamingAborted",
         "TEST_WITH_PLATFORM(RebNativeWasmBytesStreamingAborted, MockPlatform)"),
        ("RebNativeWasmBytesStreamingRepeated",
         "TEST_WITH_PLATFORM(RebNativeWasmBytesStreamingRepeated, MockPlatform)"),
    ):
        assert declaration in records, name
        assert any(entry.endswith("/" + name) for entry in TEST_NAMES), name
    attribute = (v8_patches / "0012-attribute-wasm-br-table-direct-caller.patch").read_text()
    assert "TEST(RebNativeBrTableDirectCaller)" in attribute
    assert "RebNativeBrTableDirectCaller" in TEST_NAMES
    assert not (v8_patches / "0012-report-wasm-dispatch-scope-gaps.patch").exists()
    assert not (chromium_patches / "0022-report-wasm-dispatch-scope-gaps.patch").exists()
    v8_names = [patch.name for patch in patches]
    assert v8_names.index("0013-record-wasm-execution-outcomes.patch") < v8_names.index(
        "0014-report-wasm-dispatch-scope-gaps.patch")
    chromium_names = sorted(patch.name for patch in chromium_patches.glob("*.patch"))
    assert chromium_names.index("0023-record-wasm-execution-outcomes.patch") < chromium_names.index(
        "0024-report-wasm-dispatch-scope-gaps.patch")
    chromium_scope = (chromium_patches / "0024-report-wasm-dispatch-scope-gaps.patch").read_text()
    assert "CaptureWasmExecutionTrap" in chromium_scope
    assert "SetWasmDispatchScopeCallback" in chromium_scope
    assert "IsWorkletGlobalScope" in (
        chromium_patches / "0017-observe-native-wasm-dispatch.patch"
    ).read_text()
    assert (chromium_patches / "0024-report-wasm-dispatch-scope-gaps.patch").is_file()
    assert "WasmDirectCaller" in (
        chromium_patches / "0022-attribute-wasm-br-table-direct-caller.patch"
    ).read_text()
    assert binary_dependencies("deps={'tool':{'dep_type':'gcs'},'src':'git','gn':{'dep_type':'cipd'}}") == {
        "v8/tool": None, "v8/gn": None,
    }
    with tempfile.TemporaryDirectory() as directory:
        # Resolve once: macOS temp directories live behind a /var symlink.
        root = Path(directory).resolve()
        system = root / "system"
        (system / "bin").mkdir(parents=True)
        resource = root / "resource"
        (resource / "include").mkdir(parents=True)
        builtins = root / "libclang_rt.builtins-x86_64.a"
        builtins.write_bytes(b"!<arch>\n")
        for name in (*COMPILER_DRIVERS, "ld.lld"):
            tool = system / "bin" / name
            tool.write_text("#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\"\n")
            tool.chmod(0o755)
        view = create_clang_toolchain_view(root / "view", system, resource, builtins)
        linked = view / "lib/clang/23/lib/x86_64-unknown-linux-gnu/libclang_rt.builtins.a"
        assert linked.resolve() == builtins and linked.read_bytes() == builtins.read_bytes()
        assert (view / "bin/ld.lld").resolve() == system / "bin/ld.lld"
        for name in COMPILER_DRIVERS:
            seen = subprocess.check_output(
                [str(view / "bin" / name), "-c", "a b.cc", *DROPPED_COMPILER_FLAGS,
                 "-Wno-unused-parameter"], text=True).splitlines()
            # The real driver runs under its own name with every other argument intact.
            assert seen == [str(system / "bin" / name), "-c", "a b.cc", "-Wno-unused-parameter"], seen
            assert hashlib.sha256((system / "bin" / name).read_bytes()).hexdigest() in (
                view / "bin" / name).read_text()
        builtins.write_text("not an archive")
        try:
            create_clang_toolchain_view(root / "invalid", system, resource, builtins)
        except ValueError:
            pass
        else:
            raise AssertionError("Invalid builtins must fail closed")
    check_claim(claim_work_directory, WORK_MARKER, ("running", "failed"), "passed")
    check_gn_cache()
    subprocess.check_call(["python3", str(ROOT / "tools/check-native-api-classification.py"), "--self-test"])
    subprocess.check_call(["python3", str(ROOT / "tools/check-native-host-label.py"), "--self-test"])
    print("PASS standalone adapter preserves every production C++ hunk and excludes only embedder GN wiring")


# Written inside a work directory this tool creates, so a rerun can tell its
# own interrupted or failed attempt from a checkout it must never reset.
WORK_MARKER = ".reb-native-v8-work.json"


def write_json(path, value):
    """Replace a status record only with complete bytes."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=f".{path.name}.", delete=False) as target:
        temporary = Path(target.name)
        target.write(json.dumps(value, indent=2) + "\n")
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def claim_work_directory(work):
    """Create the work directory, or replace only one this tool left unfinished."""
    marker = work / WORK_MARKER
    if work.is_symlink():
        raise ValueError("The work directory must not be a symlink")
    if work.exists() and any(work.iterdir()):
        status = None
        if marker.is_file() and not marker.is_symlink():
            try:
                status = json.loads(marker.read_text()).get("status")
            except (ValueError, AttributeError):
                status = None
        if status not in ("running", "failed"):
            raise ValueError("Use a fresh work directory; existing checkouts are never reset")
        print(f"Removing the unfinished work directory an earlier attempt left in {work}", flush=True)
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)
    write_json(marker, {"status": "running"})


# GN is built from the exact revision V8's DEPS pins, so one built binary
# serves every later run with the same V8 pin and compiler. The record names
# both and the binary's digest; anything else is rebuilt, never trusted.
GN_CACHE_RECORD = "gn-binary.json"


def cached_gn(cache_dir, gn_revision, compiler):
    """Return the cached GN for this revision and compiler, or None."""
    binary = cache_dir / gn_revision / "gn"
    record = binary.parent / GN_CACHE_RECORD
    if binary.is_symlink() or record.is_symlink() or not binary.is_file() or not record.is_file():
        return None
    try:
        expected = json.loads(record.read_text())
    except ValueError:
        return None
    if not isinstance(expected, dict):
        return None
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    if expected != {"gn_revision": gn_revision, "compiler": compiler, "sha256": digest}:
        return None
    return binary


def store_gn(cache_dir, gn_revision, compiler, built):
    """Keep a built GN for later runs and return its digest."""
    binary = cache_dir / gn_revision / "gn"
    binary.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(built, binary)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    write_json(binary.parent / GN_CACHE_RECORD,
               {"gn_revision": gn_revision, "compiler": compiler, "sha256": digest})
    return digest


def check_gn_cache():
    """A cached GN is reused only for its own revision, compiler and bytes."""
    with tempfile.TemporaryDirectory() as directory:
        cache = Path(directory) / "cache"
        built = Path(directory) / "built-gn"
        built.write_bytes(b"gn binary")
        revision, other = "a" * 40, "b" * 40
        assert cached_gn(cache, revision, "clang 23") is None
        digest = store_gn(cache, revision, "clang 23", built)
        assert digest == hashlib.sha256(b"gn binary").hexdigest()
        assert cached_gn(cache, revision, "clang 23") == cache / revision / "gn"
        assert cached_gn(cache, other, "clang 23") is None
        assert cached_gn(cache, revision, "clang 24") is None
        (cache / revision / "gn").write_bytes(b"altered")
        assert cached_gn(cache, revision, "clang 23") is None
        (cache / revision / GN_CACHE_RECORD).write_text("not json")
        assert cached_gn(cache, revision, "clang 23") is None


def check_claim(claim, marker, incomplete, complete):
    """A rerun replaces only this tool's own unfinished directory."""
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "target"
        claim(target)
        (target / "partial").write_text("left by an interrupted attempt")
        for status in incomplete:
            (target / marker).write_text(json.dumps({"status": status}))
            (target / "partial").write_text("left by an interrupted attempt")
            claim(target)
            assert not (target / "partial").exists()
        for status in (complete, None):
            (target / marker).write_text(json.dumps({"status": status}))
            (target / "kept").write_text("not ours to remove")
            try:
                claim(target)
            except ValueError:
                pass
            else:
                raise AssertionError(f"Directory with status {status} was replaced")
            assert (target / "kept").exists()
        (target / marker).unlink()
        try:
            claim(target)
        except ValueError:
            pass
        else:
            raise AssertionError("Unmarked directory was replaced")
        assert (target / "kept").exists()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--work-dir", type=Path)
    parser.add_argument("--receipt", type=Path)
    # A V8 compile job peaks near 2 GiB, so CI passes the runner's core count
    # (4 cores and 16 GiB on the hosted Linux runner) and the default stays low.
    parser.add_argument("--jobs", type=int, default=2, help="Parallel compile and fetch jobs (1 to 64)")
    parser.add_argument("--ccache-dir", type=Path, help="Optional isolated compiler-object cache")
    parser.add_argument("--v8-target-cpu", choices=V8_TARGET_CPUS, default="x64",
                        help="Processor V8 generates code for; arm64 runs in V8's simulator")
    parser.add_argument("--gn-cache-dir", type=Path,
                        help="Optional cache of the GN binary built for V8's pinned GN revision")
    args = parser.parse_args()
    if not 1 <= args.jobs <= 64:
        parser.error("--jobs must be between 1 and 64")
    if args.self_test:
        self_test()
        return
    if args.work_dir is None or args.receipt is None:
        parser.error("--work-dir and --receipt are required")
    claim_work_directory(args.work_dir.absolute())
    work = args.work_dir.resolve()
    receipt = {
        "status": "running", "profile": "standalone-system-clang23-hardened-libcxx-not-Brave",
        "v8_target_cpu": args.v8_target_cpu, "simulator": args.v8_target_cpu != "x64",
        "tests": {}, "patches": [], "brave_validated": False,
        "public_native_hook_validated": False,
    }
    def save_receipt():
        write_json(args.receipt, receipt)

    save_receipt()
    # Explicit disposable checkouts must not inherit Git hook routing/config.
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    for variable, directory in {
        "HOME": ".home", "XDG_CONFIG_HOME": ".config", "XDG_CACHE_HOME": ".cache",
        "VPYTHON_VIRTUALENV_ROOT": ".vpython", "CIPD_CACHE_DIR": ".cipd",
    }.items():
        path = work / directory
        path.mkdir()
        env[variable] = str(path)
    if args.ccache_dir is not None:
        cache_dir = args.ccache_dir.resolve()
        cache_dir.mkdir(parents=True, exist_ok=True)
        if shutil.which("ccache", path=env["PATH"]) is None:
            raise RuntimeError("--ccache-dir requires ccache")
        # Never inherit a remote cache, permissive sloppiness or cached config.
        env = {key: value for key, value in env.items() if not key.startswith("CCACHE_")}
        cache_config = work / "ccache.conf"
        cache_config.write_text("")
        env.update(CCACHE_DIR=str(cache_dir), CCACHE_CONFIGPATH=str(cache_config),
                   CCACHE_COMPILERCHECK="content", CCACHE_MAXSIZE="6G",
                   CCACHE_BASEDIR=str(work), CCACHE_COMPRESS="true")
        receipt["compiler_cache"] = {"path": str(cache_dir), "max_size": "6G",
                                     "compiler_check": "content", "sloppiness": "none"}
    env.update(DEPOT_TOOLS_UPDATE="0", DEPOT_TOOLS_METRICS="0", CC="clang-23", CXX="clang++-23")

    def run(command, cwd=work, capture=False):
        receipt["stage"] = " ".join(map(str, command))
        print("RUN", receipt["stage"], flush=True)
        save_receipt()
        if capture:
            result = subprocess.check_output(command, cwd=cwd, env=env, text=True, timeout=300)
            receipt["last_successful_stage"] = receipt["stage"]
            save_receipt()
            return result
        process = subprocess.Popen(command, cwd=cwd, env=env, start_new_session=True)
        try:
            # A cold -j2 V8 cctest compile was 1650/1981 objects at 90 minutes.
            # The job timeout is 180 minutes and leaves room for the tests.
            deadline = time.monotonic() + 140 * 60
            while process.poll() is None:
                if shutil.disk_usage(work).free < 1024 ** 3:
                    raise RuntimeError("Stopped owned build before exhausting disk")
                if time.monotonic() > deadline:
                    raise TimeoutError("Owned build stage exceeded 140 minutes")
                try:
                    process.wait(timeout=0.25)
                except subprocess.TimeoutExpired:
                    pass
            if process.returncode:
                raise subprocess.CalledProcessError(process.returncode, command)
            receipt["last_successful_stage"] = receipt["stage"]
            save_receipt()
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()

    def checkout(url, revision, path, full=False):
        run(["git", "clone", *([] if full else ["--depth=1"]), "--no-checkout", url, str(path)])
        run(["git", "fetch", *([] if full else ["--depth=1"]), "origin", revision], path)
        run(["git", "checkout", "--detach", "FETCH_HEAD"], path)
        assert run(["git", "rev-parse", "HEAD"], path, True).strip() == revision

    try:
        if shutil.disk_usage(work).free < 8 * 1024 ** 3:
            raise RuntimeError("Need at least 8 GiB free before standalone source setup")
        base_path = env["PATH"]
        compiler_paths = {}
        for name in ("clang-23", "clang++-23"):
            resolved = shutil.which(name, path=base_path)
            if resolved is None:
                raise RuntimeError("Missing required compiler: " + name)
            compiler_paths[name] = str(Path(resolved).resolve())
        clang_base = Path(compiler_paths["clang-23"]).parent.parent
        for name in ("clang", "clang++", "llvm-ar", "llvm-nm", "llvm-readelf", "ld.lld"):
            if not (clang_base / "bin" / name).is_file():
                raise RuntimeError("Incomplete system LLVM toolchain: " + name)
        receipt["compiler"] = run([compiler_paths["clang++-23"], "--version"], capture=True).splitlines()[0]
        receipt["c_compiler"] = run([compiler_paths["clang-23"], "--version"], capture=True).splitlines()[0]
        receipt["compiler_paths"] = compiler_paths
        resource_dir = Path(run([compiler_paths["clang-23"], "-print-resource-dir"], capture=True).strip()).resolve()
        builtins = Path(run([compiler_paths["clang-23"], "--rtlib=compiler-rt",
                             "-print-libgcc-file-name"], capture=True).strip()).resolve()
        system_clang_base = clang_base
        clang_base = create_clang_toolchain_view(work / "clang-toolchain-view",
                                                system_clang_base, resource_dir, builtins)
        receipt["system_clang_runtime"] = {
            "system_base": str(system_clang_base), "resource_dir": str(resource_dir),
            "builtins": str(builtins), "builtins_sha256": hashlib.sha256(builtins.read_bytes()).hexdigest(),
            "view": str(clang_base), "dropped_compiler_flags": list(DROPPED_COMPILER_FLAGS),
        }
        v8_pin = (ROOT / "browser/config/v8.rev").read_text().strip()
        assert re.fullmatch(r"[0-9a-f]{40}", v8_pin)
        receipt["v8_revision"] = v8_pin
        depot, v8 = work / "depot_tools", work / "v8"
        checkout("https://chromium.googlesource.com/chromium/tools/depot_tools.git", DEPOT_REV, depot)
        checkout("https://github.com/v8/v8.git", v8_pin, v8)
        env["PATH"] = os.pathsep.join((str(depot), base_path))
        deps = (v8 / "DEPS").read_text()
        gn_pin = re.search(r"'gn_version': 'git_revision:([0-9a-f]{40})'", deps).group(1)
        excluded = binary_dependencies(deps)
        excluded.update({"v8/" + name: None for name in (
            "agents/shared", "test/benchmarks/data", "test/mozilla/data",
            "test/test262/data", "third_party/depot_tools",
        )})
        receipt["excluded_dependency_paths"] = sorted(excluded)
        # custom_deps=None does not suppress GCS objects in pinned gclient.
        # Its type filter applies to every recursively parsed DEPS file.
        receipt["ignored_dependency_types"] = ["gcs", "cipd"]
        (work / ".gclient").write_text("solutions = " + repr([{
            "name": "v8", "url": "https://github.com/v8/v8.git", "managed": False,
            "deps_file": "DEPS", "custom_deps": excluded,
            "custom_vars": {"checkout_benchmarks": False, "download_remoteexec_cfg": False},
        }]) + "\ntarget_os = ['linux']\n")
        run(["python3", str(depot / "gclient.py"), "sync", "--nohooks", "--noprehooks", "--shallow",
             "--ignore-dep-type=gcs", "--ignore-dep-type=cipd",
             "-j", str(args.jobs), "--revision", "v8@" + v8_pin])
        receipt["jobs"] = args.jobs
        gn_cache = None if args.gn_cache_dir is None else args.gn_cache_dir.resolve()
        gn_binary = None if gn_cache is None else cached_gn(gn_cache, gn_pin, receipt["compiler"])
        if gn_binary is not None:
            receipt["gn_binary"] = {"reused": True,
                                    "sha256": hashlib.sha256(gn_binary.read_bytes()).hexdigest()}
        else:
            gn_source = work / "gn-source"
            # GN's version generator needs its initial-commit tag/history.
            checkout("https://gn.googlesource.com/gn", gn_pin, gn_source, full=True)
            run(["python3", "build/gen.py", "--out-path=out"], gn_source)
            run(["ninja", "-C", "out", "-j", str(args.jobs), "gn"], gn_source)
            gn_binary = gn_source / "out/gn"
            digest = hashlib.sha256(gn_binary.read_bytes()).hexdigest()
            if gn_cache is not None:
                digest = store_gn(gn_cache, gn_pin, receipt["compiler"], gn_binary)
            receipt["gn_binary"] = {"reused": False, "sha256": digest}
        receipt["gn_binary"]["version"] = run([str(gn_binary), "--version"], capture=True).strip()
        receipt["gn_revision"] = gn_pin
        for patch in sorted((ROOT / "browser/integration/brave/patches/v8").glob("*.patch")):
            source, build, omitted = split_patch(patch.read_text())
            entry = {"name": patch.name, "sha256": hashlib.sha256(patch.read_bytes()).hexdigest(),
                     "omitted_embedder_gn_hunks": omitted}
            for label, content in (("source", source), ("gn", build)):
                if content:
                    temporary = work / (patch.name + "." + label)
                    temporary.write_text(content)
                    run(["git", "apply", "--check", str(temporary)], v8)
                    run(["git", "apply", str(temporary)], v8)
            receipt["patches"].append(entry)
        # Before the long compile: every public method that touches the page's
        # objects must be recorded, unobservable or a new object.
        run(["python3", str(ROOT / "tools/check-native-api-classification.py"), "--v8", str(v8)], ROOT)
        receipt["api_classification"] = "passed"
        # The browser-side label header compiles against the patched public
        # header it calls into (Chromium patch 0071 uses it).
        run(["python3", str(ROOT / "tools/check-native-host-label.py"), "--v8", str(v8)], ROOT)
        receipt["host_label_header"] = "passed"
        save_receipt()
        gn_args = gn_arguments(args.v8_target_cpu, clang_base)
        if args.ccache_dir is not None:
            gn_args += ' cc_wrapper="ccache"'
            receipt["compiler_cache"]["version"] = run(["ccache", "--version"], capture=True).splitlines()[0]
        receipt["gn_args"] = gn_args
        fixture = ROOT / "tools/quickjs-native-fixture"
        public_inputs = work / "public-quickjs"
        run(["npm", "ci", "--ignore-scripts", "--prefix", str(fixture)], ROOT)
        run(["node", str(fixture / "verify.mjs")], ROOT)
        run(["node", str(fixture / "build-native-hook.mjs"), str(public_inputs)], ROOT)
        run(["node", str(fixture / "check-native-hook-loader.mjs"), str(public_inputs)], ROOT)
        receipt["public_fixture_inputs"] = json.loads((public_inputs / "input-receipt.json").read_text())
        save_receipt()
        # V8's .gn runs GN scripts with the CIPD CPython this job never
        # fetches; the system interpreter runs them instead.
        script_python = shutil.which("python3", path=base_path)
        if script_python is None:
            raise RuntimeError("Missing python3 for GN scripts")
        receipt["gn_script_executable"] = str(Path(script_python).resolve())
        # The ICU branches first: a short build of the objects that have one,
        # so a mistake there shows before the long compile does.
        run([str(gn_binary), "gen", "out/native-intl", "--fail-on-unused-args",
             "--script-executable=" + receipt["gn_script_executable"],
             "--args=" + intl_gn_arguments(gn_args)], v8)
        run(["ninja", "-C", "out/native-intl", "-j", str(args.jobs), *INTL_OBJECTS], v8)
        receipt["intl_objects"] = list(INTL_OBJECTS)
        save_receipt()
        # The release browser's objects, on the processor it ships for.
        if args.v8_target_cpu == "arm64":
            started = time.monotonic()
            address, sha256, size = chromium_clang(deps)
            package = work / "chromium-clang.tar.xz"
            native_llvm().download(address, package, size, sha256)
            with tarfile.open(package) as archive:
                archive.extractall(v8 / CHROMIUM_CLANG, filter="data")
            package.unlink()
            receipt["release_compiler"] = {"url": address, "sha256": sha256, "version": run(
                [str(v8 / CHROMIUM_CLANG / "bin/clang++"), "--version"], capture=True).splitlines()[0]}
            # The other two configurations have Temporal off and never read this.
            crate = v8 / "third_party/rust/temporal_capi/BUILD.gn"
            crate.write_text(temporal_headers_only(crate.read_text()))
            # The plugins are off for good in the other two, by their arguments.
            settings = v8 / "gni/v8.gni"
            settings.write_text(with_plugins(settings.read_text()))
            output = str(work / RELEASE_OUTPUT)
            run([str(gn_binary), "gen", output, "--fail-on-unused-args",
                 "--script-executable=" + receipt["gn_script_executable"],
                 "--args=" + release_gn_arguments(gn_args)], v8)
            sources = [source for source in release_sources(
                patch.read_text() for patch in
                (ROOT / "browser/integration/brave/patches/v8").glob("*.patch")) if (v8 / source).is_file()]
            compdb = json.loads(run(["ninja", "-C", output, "-t", "compdb"], v8, True))
            objects = release_objects(sources, compdb, str(v8))
            run(["ninja", "-C", output, "-k", "0", "-j", str(args.jobs), *objects], v8)
            receipt["release_objects"] = {"sources": sources, "objects": objects,
                                          "seconds": round(time.monotonic() - started)}
            print(f"PASS {len(sources)} patched sources compile without debug checks and with Chromium's plugins: "
                  f"{len(objects)} objects in {receipt['release_objects']['seconds']} s", flush=True)
            save_receipt()
        run([str(gn_binary), "gen", "out/native-runtime", "--fail-on-unused-args",
             "--script-executable=" + receipt["gn_script_executable"], "--args=" + gn_args], v8)
        # -k 0 keeps compiling past a failed object, so one run reports every
        # patch that no longer builds instead of only the first.
        run(["ninja", "-C", "out/native-runtime", "-k", "0", "-j", str(args.jobs), "d8", "cctest", "reb-replay"], v8)
        binary = v8 / "out/native-runtime/cctest"
        listed = run([str(binary), "--list"], v8, True)
        tests = [cctest_name(name) for name in TEST_NAMES]
        missing = [test for test in tests if test not in listed.split()]
        if missing:
            raise RuntimeError("Expected compiled tests missing: " + ", ".join(missing))

        def record(test, outcome):
            receipt["tests"][test] = outcome
            save_receipt()

        # What a replay outside the test needs of each test's page (its global) is
        # described by the walker that describes a browser's.
        env["REB_GLOBAL_WALKER"] = str(ROOT / "tools/global-shape/walk.js")
        failed = None
        try:
            run_tests(tests, lambda test: run([str(binary), test], v8), record)
        except RuntimeError as error:
            failed = error
        # The program a researcher runs, on the recordings the tests above left.
        if env.get("REB_JS_STREAM_DIR"):
            run(["python3", str(ROOT / "tools/check-native-replays.py"),
                 "--program", str(v8 / "out/native-runtime/reb-replay"),
                 "--recordings", str(Path(env["REB_JS_STREAM_DIR"]).parent),
                 "--jobs", str(args.jobs), "--report", str(args.receipt.absolute().parent / "native-replays.json"),
                 *(["--simulated"] if args.v8_target_cpu != "x64" else [])], ROOT)
            receipt["replays"] = "passed"
        if failed is not None:
            raise failed
        if PUBLIC_TEST not in listed.split():
            raise RuntimeError("Expected public native test missing: " + PUBLIC_TEST)
        env["REB_PUBLIC_QUICKJS_WASM"] = str(public_inputs / "quickjs.wasm")
        env["REB_PUBLIC_QUICKJS_BUNDLE"] = str(public_inputs / "quickjs-native-hook.js")
        output = run([str(binary), PUBLIC_TEST], v8, True)
        print(output, end="", flush=True)
        witnesses = []
        for line in output.splitlines():
            if line.startswith('{"target":"public-quickjs-0.32.0"'):
                witnesses.append(json.loads(line))
        if len(witnesses) != 1:
            raise RuntimeError("Expected exactly one completed public native-hook witness")
        witness = witnesses[0]
        if not (witness.get("native_hook_validated") is True
                and witness.get("brave_validated") is False
                and witness.get("host_calls") == 8
                and isinstance(witness.get("dispatches"), int)
                and witness["dispatches"] >= 8
                # Both visit() guest calls name their caller's exact dispatch.
                and isinstance(witness.get("exact_parent_activations"), int)
                and witness["exact_parent_activations"] >= 2):
            raise RuntimeError("Incomplete public native-hook witness")
        receipt["public_native_hook"] = witness
        receipt["public_native_hook_validated"] = True
        receipt["tests"][PUBLIC_TEST] = "passed"
        receipt["status"] = "passed"
        receipt["limits"] = ["No Brave/Blink build or browser execution"]
        if receipt["simulator"]:
            receipt["limits"].append("Generated arm64 code ran in V8's simulator, not on an arm64 processor")
    except Exception as error:
        receipt["status"] = "failed"
        receipt["error"] = str(error)
        raise
    finally:
        if args.ccache_dir is not None:
            try:
                stats = subprocess.run(["ccache", "--show-stats"], env=env, text=True,
                                       capture_output=True, timeout=30, check=False)
                receipt["compiler_cache"]["statistics"] = stats.stdout
            except (OSError, subprocess.TimeoutExpired) as error:
                receipt["compiler_cache"]["statistics_error"] = str(error)
        save_receipt()
        write_json(work / WORK_MARKER, {"status": receipt["status"]})


if __name__ == "__main__":
    main()

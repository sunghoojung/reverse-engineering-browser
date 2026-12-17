// Checks of the overlay's console, probe queue and worker transport code that
// main runs after the event demo. Each prints its own result.
#ifndef REB_EVENT_DEMO_NATIVE_CHECKS_HPP_
#define REB_EVENT_DEMO_NATIVE_CHECKS_HPP_

#include <cstdint>

namespace event_demo {

bool CheckNativeConsoleMessages();
bool CheckNativeQueueLimits();
bool CheckNativeQueueClose();
bool CheckNativeQueueSequences();
bool CheckNativeQueueNotifications(std::uint64_t iterations);
bool CheckNativeQueueProducers();
bool MeasureNativeQueueReuse(std::uint64_t iterations);

bool CheckNativeWorkerSources();
bool CheckNativeWorkerSourceUrls();
bool CheckNativeWorkerSourceConcurrency();

bool CheckNativeWorkerObservations();
bool CheckNativeWorkerMessageTags();
bool CheckNativeWorkerObservationConcurrency();

bool CheckNativeWorkerAuthority();
bool CheckNativeWorkerTransfer();
bool CheckNativeWorkerTransferPressure();
bool CheckNativeWorkerTransferRejection();
bool CheckNativeWorkerTransferRetirement();
bool CheckNativeWorkerTransferControls();
bool CheckNativeWorkerTransferLifetime();

}  // namespace event_demo

#endif  // REB_EVENT_DEMO_NATIVE_CHECKS_HPP_

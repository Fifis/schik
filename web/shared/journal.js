// Shared journal of the triad: timestamped lines at the foot of the page (the «Журнал» block).
// Synchronised from reconciler/shared/ by sync-shared.sh: edit it here, never in an application's web/shared/.
//
// The format matches the journal that Schik writes from Rust: «[HH:MM:SS] message», Russian local time. The journal
// records loading, processing, copying, and their timings; it never receives the user's text itself.

export function createJournal(element) {
  return function log(message) {
    const time = new Date().toLocaleTimeString('ru-RU');
    element.append(`[${time}] ${message}\n`);
    element.scrollTop = element.scrollHeight;
  };
}

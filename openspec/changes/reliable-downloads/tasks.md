# Tasks: Reliable Downloads

Each fault has a test that repeats it with a real daemon: `cargo test -p dm-daemon --test download_faults`.

## 1. Daemon

- [x] 1.1 One partial file per download, and leftovers. Verify: `downloads_with_one_name_do_not_share_a_file`, `what_a_removed_download_left_does_not_get_into_the_next_file`.
- [x] 1.2 Cancel and delete of a complete download. Verify: `a_complete_file_can_be_deleted_after_an_attempt_to_cancel_it`, `a_file_that_cannot_be_deleted_stays_in_the_list`.
- [x] 1.3 New tries. Verify: `a_download_goes_on_by_itself_when_the_network_is_back`, `a_waiting_download_obeys_pause_resume_and_cancel`, `cargo test -p dm-daemon queue`.
- [x] 1.4 After a restart. Verify: `unfinished_downloads_go_on_after_a_restart_but_paused_ones_do_not`, `cargo test -p dm-daemon --test chaos_recovery`.
- [x] 1.5 First request, resume without ranges, web pages. Verify: `a_link_that_allows_only_get_works`, `a_file_that_cannot_be_continued_starts_again`, `a_web_page_is_not_saved_as_the_file`.

## 2. Desktop application

- [x] 2.1 "Trying again" and deletes that fail. Verify: `npx vitest run` in `apps/desktop`.

## 3. Before a push

- [ ] 3.1 Review by the Architect.
- [ ] 3.2 Update `docs/architecture/04_CORE_ENGINE_DESIGN.md` (states) after the review.

//! The approved behavior changes from v0.2.1 that task 5.3 names: each of criteria 8.1 to
//! 8.10 and 8.24 of `requirements.md` (Requirement 8) with the test that proves it.
//!
//! Most of the tests were written by the task that built the behavior; this file holds the
//! list that ties each criterion to its test, and one test that reads the files and checks
//! that every named test exists and is a test. Criteria 8.11 and 8.12 are withdrawn with
//! reranking (design decision 26) and are not in the list.

/// What each approved change is, in the words of `tasks.md`: the criterion, the change, the
/// file of its test, and the test.
const APPROVED: [(u8, &str, &str, &str); 11] = [
    (
        1,
        "query deepening works at three levels, with at most two provider calls per pass",
        "tests/deepening_loop.rs",
        "level_1_runs_one_pass_with_two_calls_and_no_third",
    ),
    (
        2,
        "a similarity threshold of 0 is sent as 0",
        "tests/ragflow_retrieval.rs",
        "sends_a_threshold_of_zero_as_zero",
    ),
    (
        3,
        "no third provider call builds the combined result",
        "tests/deepening_loop.rs",
        "level_3_combines_the_chunks_of_every_search_into_the_answer_of_the_last_one",
    ),
    (
        4,
        "a query that is empty after the characters of Table 5 come off is rejected",
        "src/validation.rs",
        "query_characters",
    ),
    (
        5,
        "text outside ASCII is written as UTF-8",
        "tests/tools.rs",
        "a_tool_result_holds_text_outside_ascii_as_utf8",
    ),
    (
        6,
        "whitespace around a dataset ID or a document ID is rejected",
        "src/validation.rs",
        "whitespace_around_an_id_is_rejected",
    ),
    (
        7,
        "an argument of the wrong JSON type is rejected before the tool runs",
        "tests/tools.rs",
        "a_missing_or_mistyped_argument_is_a_failed_call_before_any_request",
    ),
    (
        8,
        "the SDK answers a call to a tool the server does not expose",
        "tests/tools.rs",
        "a_call_to_a_tool_the_server_does_not_expose_is_answered_by_the_sdk",
    ),
    (
        9,
        "the description of `deepening_level` is the text of criterion 7.19",
        "tests/tools.rs",
        "tools_list_is_the_one_of_v0_2_1_except_for_what_requirement_8_approves",
    ),
    (
        10,
        "a RAGFlow body with a code other than 0 is a failed call",
        "tests/ragflow_retrieval.rs",
        "fails_the_call_when_the_answer_reports_a_code",
    ),
    (
        24,
        "a call that still asks for reranking retrieves without it",
        "tests/ragflow_retrieval.rs",
        "sends_the_recorded_calls_that_asked_for_reranking_as_plain_retrievals",
    ),
];

/// The text of a file of the list, read when the test binary is built.
fn source(file: &str) -> &'static str {
    match file {
        "src/validation.rs" => include_str!("../src/validation.rs"),
        "tests/deepening_loop.rs" => include_str!("deepening_loop.rs"),
        "tests/ragflow_retrieval.rs" => include_str!("ragflow_retrieval.rs"),
        "tests/tools.rs" => include_str!("tools.rs"),
        other => panic!("{other} is not a file of the list"),
    }
}

#[test]
fn each_approved_change_names_a_test_that_exists() {
    let numbers: Vec<u8> = APPROVED.iter().map(|&(number, _, _, _)| number).collect();
    assert_eq!(
        numbers,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 24],
        "criteria 8.1 to 8.10 and 8.24, in their order"
    );
    for &(number, _, file, test) in &APPROVED {
        let text = source(file);
        let at = text
            .find(&format!("fn {test}()"))
            .unwrap_or_else(|| panic!("8.{number}: {file} has no function {test}"));
        let before = text[..at].trim_end();
        // `async fn` has the attribute before the `async`.
        let before = before.strip_suffix("async").unwrap_or(before);
        let before = before.trim_end();
        let attribute = before
            .rsplit('\n')
            .next()
            .expect("a line before the function");
        assert!(
            attribute.trim_start().starts_with("#[") && attribute.contains("test"),
            "8.{number}: {test} is not a test, `{attribute}` stands before it"
        );
    }
}

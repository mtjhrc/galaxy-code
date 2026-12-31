// Aggregate the integration test modules into one libtest binary.
mod test_backend;

mod suite;

#[cfg(unix)]
#[path = "executor_requests.rs"]
mod executor_requests;

#[path = "manager_dependency_regression.rs"]
mod manager_dependency_regression;

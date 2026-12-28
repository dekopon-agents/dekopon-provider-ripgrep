use std::path::PathBuf;

pub(super) type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(super) fn component() -> TestResult<PathBuf> {
    let path = std::env::var_os("DEKOPON_PROVIDER_COMPONENT")
        .map(PathBuf::from)
        .ok_or("DEKOPON_PROVIDER_COMPONENT must point at a freshly built component")?;
    path.metadata()
        .map_err(|error| format!("DEKOPON_PROVIDER_COMPONENT {path:?}: {error}"))?;
    Ok(path)
}

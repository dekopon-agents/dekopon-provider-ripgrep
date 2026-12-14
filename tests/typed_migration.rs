use dekopon_provider_sdk::provider::{Capabilities, Capability, ImportSet, Needs, Provider};
use dekopon_ripgrep_provider::{RipgrepProvider, Search, SearchWorkspace};

#[test]
fn search_imports_nothing_and_only_search_workspace_imports_the_workspace() {
    fn typed<P: Provider>() {}
    typed::<RipgrepProvider>();
    assert_eq!(<RipgrepProvider as Provider>::ID, "ripgrep");
    assert_eq!(<Search as Capability>::NAME, "search");
    assert_eq!(<SearchWorkspace as Capability>::NAME, "search-workspace");
    assert_eq!(
        <<Search as Capability>::Needs as Needs>::IMPORTS,
        ImportSet::EMPTY
    );
    assert_eq!(
        <<SearchWorkspace as Capability>::Needs as Needs>::IMPORTS,
        ImportSet::WORKSPACE
    );
    assert_eq!(
        <<RipgrepProvider as Provider>::Capabilities as Capabilities<RipgrepProvider>>::IMPORTS,
        ImportSet::WORKSPACE
    );
}

use clap::Parser;
use galaxy_code_responses_api_proxy::Args as ResponsesApiProxyArgs;

#[ctor::ctor]
fn pre_main() {
    galaxy_code_process_hardening::pre_main_hardening();
}

pub fn main() -> anyhow::Result<()> {
    let args = ResponsesApiProxyArgs::parse();
    galaxy_code_responses_api_proxy::run_main(args)
}

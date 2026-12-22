//! Whether this card's own 16-bit float operations may take the place of the translation's
//! 32-bit forms of them (`CLANCY_NATIVE_F16=1` on an AMD card): asked of the card itself when
//! its device is made, before anything is translated (`clancy_shader::emit::f16_check` has the
//! programs and the numbers).
//!
//! D3D12 leaves the driver the rounding of a conversion to 16 bits, 16-bit denormals and which
//! NaN comes out, and a card's answer can change with its driver. So the card runs the console's
//! operations both ways, and only results equal bit for bit, every one of them, let the 16-bit
//! forms in. Anything else (a differing bit, no 16-bit operations, a check that could not run)
//! leaves the translations as without the switch.
//!
//! What a kept translation is keyed on is the outcome alone, not the driver it came out under
//! (`clancy_shader::emit::key::host_settings`): a new driver that passes again translates
//! nothing again, and a card that fails keeps the translations it has.

use std::time::{Duration, Instant};

use clancy_shader::emit::{f16_check, host};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS4, D3D12_FEATURE_DATA_D3D12_OPTIONS4, ID3D12Device,
};

/// The longest a run of one program may take: half a million threads, milliseconds on any card.
const WAIT: Duration = Duration::from_secs(10);

/// Runs the check on `device`, says the outcome in the log and tells the translator; only where
/// it is asked for (`clancy_shader::emit::half_check_wanted`), else nothing at all.
pub(crate) fn run(device: &ID3D12Device) {
    if !clancy_shader::emit::half_check_wanted() {
        return;
    }
    let since = Instant::now();
    let outcome = check(device);
    let ms = since.elapsed().as_millis() as u64;
    match &outcome {
        Ok(results) => tracing::info!(
            results,
            ms,
            "shader translation: 16-bit float operations are the card's own (CLANCY_NATIVE_F16=1): it gave the bits of \
             the 32-bit forms in every one"
        ),
        Err(why) => tracing::warn!(
            why = %why,
            ms,
            "shader translation: 16-bit float operations stay in 32 bits, as without CLANCY_NATIVE_F16: the card's own \
             did not pass the check"
        ),
    }
    clancy_shader::emit::set_host_half_checked(outcome.is_ok());
}

/// How many results the two forms were compared by, or why the card keeps the 32-bit one.
fn check(device: &ID3D12Device) -> Result<usize, String> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
    // SAFETY: the structure this feature fills, and its size.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS4,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    }
    .map_err(|e| e.message().to_string())?;
    if !options.Native16BitShaderOpsSupported.as_bool() {
        return Err("the device has no 16-bit operations".to_owned());
    }
    let programs = f16_check::programs().map_err(|e| format!("the check does not translate: {e}"))?;
    let records = f16_check::records();
    let host = host::Host { device: device.clone() };
    let mut results = 0;
    for (n, [wide, half]) in programs.iter().enumerate() {
        let wide = host.run_records(wide, &records, WAIT)?;
        let half = host.run_records(half, &records, WAIT)?;
        results += f16_check::compare(n, &wide, &half)?;
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    /// No start pays for the check but an AMD card's with the switch on.
    #[test]
    fn only_an_amd_card_with_the_switch_on_runs_it() {
        use clancy_shader::emit::half_check_wanted_for as wanted;
        assert!(wanted(true, Some(true)));
        for (amd, asked) in [(true, None), (true, Some(false)), (false, None), (false, Some(true)), (false, Some(false))] {
            assert!(!wanted(amd, asked), "amd {amd}, asked {asked:?}");
        }
    }

    /// The check on this PC's card, as the layer runs it.
    #[test]
    #[ignore = "runs on the PC's card"]
    fn this_cards_outcome() {
        let host = clancy_shader::emit::host::Host::new().expect("a device");
        println!("{:?}", super::check(&host.device));
    }
}

use context_infer::Device;

/// One GPU that `llama-server --list-devices` names, such as `Vulkan0` or `CUDA0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServerDevice {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) memory_mib: u64,
}

impl ServerDevice {
    /// The ggml backend of the device: its name without the index.
    fn backend(&self) -> &str {
        self.name
            .trim_end_matches(|character: char| character.is_ascii_digit())
    }
}

/// Where llama-server keeps a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Placement {
    Cpu,
    Gpu(String),
}

/// The lines `  Vulkan0: AMD Radeon 780M Graphics (RADV PHOENIX) (8090 MiB, 6993 MiB free)`.
pub(crate) fn parse_device_list(listing: &str) -> Vec<ServerDevice> {
    listing.lines().filter_map(parse_device_line).collect()
}

fn parse_device_line(line: &str) -> Option<ServerDevice> {
    let (name, rest) = line.trim().split_once(": ")?;
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    let (description, memory) = rest.rsplit_once(" (")?;
    let memory_mib = memory.split_once(" MiB")?.0.trim().parse().ok()?;
    Some(ServerDevice {
        name: name.to_owned(),
        description: description.to_owned(),
        memory_mib,
    })
}

/// The placement for `device`: the device of its backend with the most memory. ggml lists an
/// integrated GPU only when the machine has no discrete GPU of that backend. `None` when the
/// backend has no device; the CPU is always there.
pub(crate) fn placement(devices: &[ServerDevice], device: Device) -> Option<Placement> {
    if device == Device::Cpu {
        return Some(Placement::Cpu);
    }
    let backend = ggml_backend_name(device)?;
    devices
        .iter()
        .filter(|candidate| candidate.backend() == backend)
        .max_by_key(|candidate| candidate.memory_mib)
        .map(|chosen| Placement::Gpu(chosen.name.clone()))
}

const fn ggml_backend_name(device: Device) -> Option<&'static str> {
    match device {
        Device::Cuda => Some("CUDA"),
        Device::Vulkan => Some("Vulkan"),
        Device::Rocm => Some("ROCm"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "Available devices:
  Vulkan0: AMD Radeon 780M Graphics (RADV PHOENIX) (8090 MiB, 6993 MiB free)
  Vulkan1: NVIDIA GeForce RTX 4050 Laptop GPU (6141 MiB, 5800 MiB free)
  CUDA0: NVIDIA GeForce RTX 4050 Laptop GPU (5795 MiB, 5650 MiB free)
";

    #[test]
    fn reads_the_name_description_and_memory_of_each_device() {
        let devices = parse_device_list(LISTING);
        assert_eq!(devices.len(), 3);
        assert_eq!(
            devices.first(),
            Some(&ServerDevice {
                name: "Vulkan0".into(),
                description: "AMD Radeon 780M Graphics (RADV PHOENIX)".into(),
                memory_mib: 8090,
            })
        );
    }

    #[test]
    fn places_a_model_on_the_largest_device_of_the_backend() {
        let devices = parse_device_list(LISTING);
        assert_eq!(
            placement(&devices, Device::Vulkan),
            Some(Placement::Gpu("Vulkan0".into()))
        );
        assert_eq!(
            placement(&devices, Device::Cuda),
            Some(Placement::Gpu("CUDA0".into()))
        );
        assert_eq!(placement(&devices, Device::Rocm), None);
        assert_eq!(placement(&[], Device::Cpu), Some(Placement::Cpu));
    }
}

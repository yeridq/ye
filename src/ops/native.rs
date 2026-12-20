use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};
use ristretto_classfile::{ClassAccessFlags, ClassFile, MethodAccessFlags};
use std::{collections::BTreeMap, env, ffi::OsString, fs, path::Path};

#[cfg(windows)]
fn nvml() -> Option<Nvml> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut bytes = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(bytes.as_mut_ptr(), bytes.len() as u32) } as usize;
    if n == 0 || n >= bytes.len() {
        return None;
    }
    let dll = Path::new(&OsString::from_wide(&bytes[..n])).join("nvml.dll");
    Nvml::builder().lib_path(dll.as_os_str()).init().ok()
}

#[cfg(not(windows))]
fn nvml() -> Option<Nvml> {
    Nvml::init().ok()
}

pub(super) fn gpu(id: Option<u32>) -> Option<String> {
    let nvml = nvml()?;
    let indices = match id {
        Some(i) => i..i.checked_add(1)?,
        None => 0..nvml.device_count().ok()?,
    };
    let mut lines = Vec::new();
    for i in indices {
        let device = nvml.device_by_index(i).ok()?;
        let name = device.name().ok()?;
        let usage = device.utilization_rates().ok()?.gpu;
        let mem = device.memory_info().ok()?;
        let temp = device.temperature(TemperatureSensor::Gpu).ok()?;
        let power = device
            .power_usage()
            .map(|mw| format!("{:.2}", mw as f64 / 1000.))
            .unwrap_or_else(|_| "[N/A]".into());
        lines.push(format!(
            "{i} {name} · GPU {usage}% · {}/{} MiB · {temp}°C · {power} W",
            mem.used / 1048576,
            mem.total / 1048576
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(super) fn javap(executable: &Path, args: &[OsString]) -> Option<String> {
    if ["JDK_JAVA_OPTIONS", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS"]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return None;
    }
    let [flag, class] = args else { return None };
    if flag != "-public" {
        return None;
    }
    let class = class.to_str()?;
    if executable.components().count() > 1 && !executable.is_file() {
        return None;
    }
    if class.ends_with(".class") && !class.starts_with('-') {
        let path = Path::new(class);
        if !path.is_file() || path.metadata().ok()?.len() > 8 * 1024 * 1024 {
            return None;
        }
        return signatures(&fs::read(path).ok()?);
    }
    if !class
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._$".contains(&b))
    {
        return None;
    }
    let executable = if executable.is_file() && executable.is_absolute() {
        executable.to_owned()
    } else {
        which::which(executable).ok()?.canonicalize().ok()?
    };
    let modules = executable.parent()?.parent()?.join("lib/modules");
    let image = jimage_rs::JImage::open(&modules).ok()?;
    let resource = image
        .find_resource(&format!("/java.base/{}.class", class.replace('.', "/")))
        .ok()??;
    signatures(&resource)
}

fn reference(signature: &mut &str, depth: u8) -> Option<String> {
    if depth > 20 {
        return None;
    }
    let s = signature.strip_prefix('L')?;
    let end = s.find(['<', ';'])?;
    let mut name = s[..end].replace('/', ".");
    *signature = &s[end..];
    if let Some(rest) = signature.strip_prefix('<') {
        *signature = rest;
        let mut args = Vec::new();
        while !signature.starts_with('>') {
            args.push(reference(signature, depth + 1)?);
        }
        *signature = &signature[1..];
        name.push_str(&format!("<{}>", args.join(", ")));
    }
    *signature = signature.strip_prefix(';')?;
    Some(name)
}

fn signatures(bytes: &[u8]) -> Option<String> {
    use ristretto_classfile::attributes::Attribute;
    let class = ClassFile::from_slice(bytes).ok()?;
    let name = class.class_name().ok()?.to_string().replace('/', ".");
    let mut head = format!("{} {name}", class.access_flags.as_code());
    let signature = class.attributes.iter().find_map(|a| match a {
        Attribute::Signature {
            signature_index, ..
        } => Some(*signature_index),
        _ => None,
    });
    let generic = if let Some(index) = signature {
        Some(class.constant_pool.try_get_utf8(index).ok()?.to_string())
    } else {
        None
    };
    let mut types = generic.as_deref();
    let mut lookup = |index| {
        if let Some(s) = types.as_mut() {
            return reference(s, 0);
        }
        class
            .constant_pool
            .try_get_class(index)
            .ok()
            .map(|s| s.to_string().replace('/', "."))
    };
    if class.super_class != 0 {
        let parent = lookup(class.super_class)?;
        if parent != "java.lang.Object" {
            head.push_str(&format!(" extends {parent}"));
        }
    }
    if !class.interfaces.is_empty() {
        head.push_str(
            if class.access_flags.contains(ClassAccessFlags::INTERFACE) {
                " extends "
            } else {
                " implements "
            },
        );
        head.push_str(
            &class
                .interfaces
                .into_iter()
                .map(&mut lookup)
                .collect::<Option<Vec<_>>>()?
                .join(", "),
        );
    }
    if types.is_some_and(|s| !s.is_empty()) {
        return None;
    }
    let mut methods = BTreeMap::new();
    for member in class.methods {
        if !member.access_flags.contains(MethodAccessFlags::PUBLIC) {
            continue;
        }
        let mut label = class
            .constant_pool
            .try_get_utf8(member.name_index)
            .ok()?
            .to_string();
        if label == "<init>" {
            label = name.clone()
        }
        *methods.entry(label).or_insert(0usize) += 1;
    }
    if methods.values().sum::<usize>() < 8 {
        return None;
    }
    Some(super::method_summary(head, methods))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_generic_superinterfaces_without_losing_type_arguments() {
        let mut sig = "Ljava/lang/Object;Ljava/lang/Comparable<Ljava/lang/String;>;";
        assert_eq!(
            super::reference(&mut sig, 0).as_deref(),
            Some("java.lang.Object")
        );
        assert_eq!(
            super::reference(&mut sig, 0).as_deref(),
            Some("java.lang.Comparable<java.lang.String>")
        );
        assert!(sig.is_empty());
        assert!(super::reference(&mut "<T:Ljava/lang/Object;>", 0).is_none());
    }
}

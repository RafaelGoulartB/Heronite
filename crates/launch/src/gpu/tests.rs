use serde_json::json;

use super::*;
use crate::probe::FakeProbe;

fn gpu(v: Value) -> Gpu {
    Gpu::from_map(v.as_object().unwrap())
}

fn probe() -> FakeProbe {
    FakeProbe::new("/h")
        .with_file("/sys/bus/pci/devices/0000:01:00.0/vendor", b"0x10de\n")
        .with_file("/sys/bus/pci/devices/0000:01:00.0/device", b"0x2f04\n")
        .with_file("/sys/bus/pci/devices/0000:01:00.0/boot_vga", b"1\n")
        .with_file("/sys/bus/pci/devices/0000:0d:00.0/vendor", b"0x1002\n")
        .with_file("/sys/bus/pci/devices/0000:0d:00.0/device", b"0x164e\n")
        .with_file("/sys/bus/pci/devices/0000:0d:00.0/boot_vga", b"0\n")
}

#[test]
fn picking_a_card_sets_mesa_and_nvidia_selection() {
    let p = probe();
    let e = env(&gpu(json!({"heroniteGpuDevice": "0000:0d:00.0"})), &p);
    assert_eq!(e["DRI_PRIME"], "pci-0000_0d_00_0");
    assert_eq!(e["MESA_VK_DEVICE_SELECT"], "1002:164e");
    assert_eq!(e["__GLX_VENDOR_LIBRARY_NAME"], "mesa");
    assert!(!e.contains_key("__NV_PRIME_RENDER_OFFLOAD"));
    let e = env(&gpu(json!({"heroniteGpuDevice": "0000:01:00.0"})), &p);
    assert_eq!(e["MESA_VK_DEVICE_SELECT"], "10de:2f04");
    assert!(!e.contains_key("__NV_PRIME_RENDER_OFFLOAD"));
    let laptop = FakeProbe::new("/h")
        .with_file("/sys/bus/pci/devices/0000:01:00.0/vendor", b"0x10de")
        .with_file("/sys/bus/pci/devices/0000:01:00.0/device", b"0x28e0");
    let e = env(&gpu(json!({"heroniteGpuDevice": "0000:01:00.0"})), &laptop);
    assert_eq!(e["__NV_PRIME_RENDER_OFFLOAD"], "1");
    assert_eq!(e["__VK_LAYER_NV_optimus"], "NVIDIA_only");
    assert_eq!(e["__GLX_VENDOR_LIBRARY_NAME"], "nvidia");
    assert!(env(&gpu(json!({"heroniteGpuDevice": "0000:09:00.0"})), &p).is_empty());
    assert!(env(&gpu(json!({})), &p).is_empty());
    let e = env(&gpu(json!({"nvidiaPrime": true})), &p);
    assert_eq!((e["DRI_PRIME"].as_str(), e["__NV_PRIME_RENDER_OFFLOAD"].as_str()), ("1", "1"));
    assert_eq!(env(&gpu(json!({"nvidiaPrime": true, "heroniteGpuDevice": "0000:0d:00.0"})), &p)["DRI_PRIME"], "pci-0000_0d_00_0");
}

#[test]
fn dxvk_config_keeps_the_users_items_last() {
    let g = gpu(json!({"heroniteGpuVendor": "nvidia", "heroniteGpuVram": 4096}));
    assert_eq!(wine_env(&g, true, None)["DXVK_CONFIG"], "dxgi.customVendorId=10de;dxgi.maxDeviceMemory=4096");
    assert_eq!(
        wine_env(&g, true, Some("d3d11.maxFeatureLevel=11_0"))["DXVK_CONFIG"],
        "dxgi.customVendorId=10de;dxgi.maxDeviceMemory=4096;d3d11.maxFeatureLevel=11_0"
    );
    assert!(!wine_env(&Gpu::default(), true, Some("a=1")).contains_key("DXVK_CONFIG"), "the user's own value stays theirs");
}

#[test]
fn foreign_variables_stay_plain() {
    let mut env: Vec<(String, String)> = vec![
        ("DXVK_CONFIG".into(), "dxgi.syncInterval=0;d3d11.cachedDynamicResources=a".into()),
        ("PROTON_DLSS_INDICATOR".into(), "1".into()),
        ("DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION".into(), "render_preset_j".into()),
        ("DRI_PRIME".into(), "1".into()),
        ("__GL_SHADER_DISK_CACHE_SKIP_CLEANUP".into(), "1".into()),
    ];
    let mut s = Map::new();
    read_launch_options(&mut env, &mut s);
    let g = Gpu::from_map(&s);
    assert_eq!(g, Gpu::default());
    assert!(env.contains(&("DXVK_CONFIG".into(), "d3d11.cachedDynamicResources=a;dxgi.syncInterval=0".into())));
    assert_eq!(env.len(), 5);
}

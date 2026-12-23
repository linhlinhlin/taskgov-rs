//! Native Windows x64 NT structures for `NtQuerySystemInformation`.
//!
//! Microsoft's public `winternl.h` omits several documented kernel fields
//! (such as `CreateTime`, `WorkingSetSize`, `HandleCount`, I/O transfer counters,
//! and `SystemExtendedHandleInformation`). Declaring the exact x64 ABI layout here
//! with compile-time size checks lets us snapshot all processes and threads in a
//! single syscall with minimal CPU overhead.

use core::ffi::c_void;

pub const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
pub const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION_CLASS: u32 = 8;
pub const SYSTEM_EXTENDED_HANDLE_INFORMATION_CLASS: u32 = 64;
pub const PROCESS_HANDLE_INFORMATION_CLASS: u32 = 51;
pub const OBJECT_TYPES_INFORMATION_CLASS: u32 = 3;

pub const STATUS_SUCCESS: i32 = 0;
pub const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16,
    pub buffer: *mut u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClientId {
    pub unique_process: usize,
    pub unique_thread: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemThreadInformation {
    pub kernel_time: i64,
    pub user_time: i64,
    pub create_time: i64,
    pub wait_time: u32,
    pub start_address: usize,
    pub client_id: ClientId,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub thread_state: u32,
    pub wait_reason: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemProcessInformation {
    pub next_entry_offset: u32,
    pub number_of_threads: u32,
    pub working_set_private_size: i64,
    pub hard_fault_count: u32,
    pub number_of_threads_high_watermark: u32,
    pub cycle_time: u64,
    pub create_time: i64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub image_name: UnicodeString,
    pub base_priority: i32,
    pub unique_process_id: usize,
    pub inherited_from_unique_process_id: usize,
    pub handle_count: u32,
    pub session_id: u32,
    pub unique_process_key: usize,
    pub peak_virtual_size: usize,
    pub virtual_size: usize,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_page_count: usize,
    pub read_operation_count: i64,
    pub write_operation_count: i64,
    pub other_operation_count: i64,
    pub read_transfer_count: i64,
    pub write_transfer_count: i64,
    pub other_transfer_count: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemHandleTableEntryInfoEx {
    pub object: *mut c_void,
    pub unique_process_id: usize,
    pub handle_value: usize,
    pub granted_access: u32,
    pub creator_back_trace_index: u16,
    pub object_type_index: u16,
    pub handle_attributes: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct SystemHandleInformationExHeader {
    pub number_of_handles: usize,
    pub reserved: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProcessHandleTableEntryInfo {
    pub handle_value: usize,
    pub handle_count: usize,
    pub pointer_count: usize,
    pub granted_access: u32,
    pub object_type_index: u32,
    pub handle_attributes: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct ProcessHandleSnapshotHeader {
    pub number_of_handles: usize,
    pub reserved: usize,
}

#[repr(C)]
pub struct ObjectTypesInformationHeader {
    pub number_of_types: u32,
}

/// Exact Windows 10/11 x64 layout for `OBJECT_TYPE_INFORMATION` (104 bytes = 0x68).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ObjectTypeInformation {
    pub type_name: UnicodeString,
    pub total_number_of_objects: u32,
    pub total_number_of_handles: u32,
    pub total_paged_pool_usage: u32,
    pub total_non_paged_pool_usage: u32,
    pub total_name_pool_usage: u32,
    pub total_handle_table_usage: u32,
    pub high_water_number_of_objects: u32,
    pub high_water_number_of_handles: u32,
    pub high_water_paged_pool_usage: u32,
    pub high_water_non_paged_pool_usage: u32,
    pub high_water_name_pool_usage: u32,
    pub high_water_handle_table_usage: u32,
    pub invalid_attributes: u32,
    pub generic_mapping: [u32; 4],
    pub valid_access_mask: u32,
    pub security_required: u8,
    pub maintain_handle_count: u8,
    pub type_index: u8,
    pub reserved_byte: u8,
    pub pool_type: u32,
    pub default_paged_pool_charge: u32,
    pub default_non_paged_pool_charge: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemProcessorPerformanceInformation {
    pub idle_time: i64,
    pub kernel_time: i64,
    pub user_time: i64,
    pub dpc_time: i64,
    pub interrupt_time: i64,
    pub interrupt_count: u32,
    pub reserved: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<UnicodeString>() == 16);
    assert!(core::mem::size_of::<SystemProcessorPerformanceInformation>() == 48);
    assert!(core::mem::size_of::<SystemThreadInformation>() == 80);
    assert!(core::mem::size_of::<SystemProcessInformation>() == 256);
    assert!(core::mem::size_of::<SystemHandleTableEntryInfoEx>() == 40);
    assert!(core::mem::size_of::<SystemHandleInformationExHeader>() == 16);
    assert!(core::mem::size_of::<ProcessHandleTableEntryInfo>() == 40);
    assert!(core::mem::size_of::<ProcessHandleSnapshotHeader>() == 16);
    assert!(core::mem::size_of::<ObjectTypeInformation>() == 104);
};

#[link(name = "ntdll")]
extern "system" {
    pub fn NtQuerySystemInformation(
        system_information_class: u32,
        system_information: *mut c_void,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    pub fn NtQueryInformationProcess(
        process_handle: *mut c_void,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    pub fn NtQueryObject(
        handle: *mut c_void,
        object_information_class: u32,
        object_information: *mut c_void,
        object_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

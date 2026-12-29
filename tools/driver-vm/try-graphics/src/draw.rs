// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draw with one of Mesa's Vulkan drivers, without a screen: the card draws a picture into its own memory, copies it to the
//! computer's memory, and the program looks at it. That is the way pictures are to go from the graphics guest (ADR-0071).

use ash::vk;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{self, Write};
use std::time::{Duration, Instant};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const BYTES: u64 = WIDTH as u64 * HEIGHT as u64 * 4;
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
/// Rows whose every pixel is known.
const CHECKED_ROWS: u32 = 64;
/// Rounds of work for each pixel. `STEPS=1` on Linux's command line is for a try without a real card.
const STEPS: u32 = 128;
/// Long enough for the card to raise its clock.
const DRAW_FOR: Duration = Duration::from_secs(4);
const PATIENCE: u64 = 10_000_000_000;

type Result<T> = std::result::Result<T, String>;

fn vk_error(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |error| format!("{what}: {error:?}")
}

/// Load the driver itself, without Vulkan's loader and its files.
fn entry(library: &str) -> Result<ash::Entry> {
    let name = CString::new(library).map_err(|error| error.to_string())?;
    // SAFETY: the library is one of Mesa's drivers from the same image. It is never unloaded.
    unsafe {
        let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW);
        if handle.is_null() {
            let error = libc::dlerror();
            let error = if error.is_null() {
                c"unknown"
            } else {
                CStr::from_ptr(error)
            };
            return Err(format!("dlopen: {}", error.to_string_lossy()));
        }
        let negotiate = libc::dlsym(handle, c"vk_icdNegotiateLoaderICDInterfaceVersion".as_ptr());
        if !negotiate.is_null() {
            let negotiate: extern "system" fn(*mut u32) -> vk::Result =
                std::mem::transmute(negotiate);
            let mut version = 5;
            negotiate(&raw mut version)
                .result()
                .map_err(vk_error("negotiate"))?;
        }
        let get = libc::dlsym(handle, c"vk_icdGetInstanceProcAddr".as_ptr());
        if get.is_null() {
            return Err("not a Vulkan driver".into());
        }
        let get: unsafe extern "system" fn(
            vk::Instance,
            *const c_char,
        ) -> Option<unsafe extern "system" fn()> = std::mem::transmute::<*mut c_void, _>(get);
        Ok(ash::Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: get,
        }))
    }
}

/// Draw on every device that the driver finds. Prints a line that begins with `result:` for each.
pub fn run(library: &str, picture: Option<&str>) -> Result<()> {
    let entry = entry(library)?;
    let app = vk::ApplicationInfo::default()
        .application_name(c"toren-try-graphics")
        .api_version(vk::API_VERSION_1_1);
    // SAFETY (this function): handles come from this instance, which outlives them.
    let instance = unsafe {
        entry.create_instance(
            &vk::InstanceCreateInfo::default().application_info(&app),
            None,
        )
    }
    .map_err(vk_error("instance"))?;
    let devices = unsafe { instance.enumerate_physical_devices() }.map_err(vk_error("devices"))?;
    if devices.is_empty() {
        return Err("no device".into());
    }
    for device in devices {
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        unsafe { instance.get_physical_device_properties2(device, &mut properties) };
        let base = properties.properties;
        let text = |text: &[c_char]| {
            let bytes: Vec<u8> = text
                .iter()
                .take_while(|&&c| c != 0)
                .map(|&c| c as u8)
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let version = base.api_version;
        let title = format!(
            "{:04x}:{:04x} {} | Vulkan {}.{}.{}",
            base.vendor_id,
            base.device_id,
            text(&base.device_name),
            vk::api_version_major(version),
            vk::api_version_minor(version),
            vk::api_version_patch(version)
        );
        println!(
            "driver: {} {}",
            text(&driver.driver_name),
            text(&driver.driver_info)
        );
        match draw(&instance, device, &base.limits, picture) {
            Ok(measured) => println!("result: OK {title} | {measured}"),
            Err(error) => println!("result: FAILED {title} | {error}"),
        }
    }
    Ok(())
}

fn draw(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    limits: &vk::PhysicalDeviceLimits,
    picture: Option<&str>,
) -> Result<String> {
    let steps = std::env::var("STEPS")
        .ok()
        .and_then(|steps| steps.parse().ok())
        .unwrap_or(STEPS);
    // SAFETY (this function): everything is made from `device` and used while it lives; the process ends afterwards, so
    // nothing is destroyed by hand. The card is waited for before its memory is read.
    unsafe {
        let families = instance.get_physical_device_queue_family_properties(physical);
        let family = families
            .iter()
            .position(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .ok_or("no graphics queue")?;
        let timed = families[family].timestamp_valid_bits > 0;
        let family = family as u32;
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let device = instance
            .create_device(
                physical,
                &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
                None,
            )
            .map_err(vk_error("device"))?;
        let queue = device.get_device_queue(family, 0);
        let memory = instance.get_physical_device_memory_properties(physical);
        let types = &memory.memory_types[..memory.memory_type_count as usize];
        let own: u64 = memory.memory_heaps[..memory.memory_heap_count as usize]
            .iter()
            .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .map(|heap| heap.size)
            .sum();
        // The first type with all of `wanted`, and none of `unwanted` if that can be had.
        let find =
            |bits: u32, wanted: vk::MemoryPropertyFlags, unwanted: vk::MemoryPropertyFlags| {
                let fits = |strict: bool| {
                    types.iter().enumerate().position(|(at, kind)| {
                        bits & 1 << at != 0
                            && kind.property_flags.contains(wanted)
                            && !(strict && kind.property_flags.intersects(unwanted))
                    })
                };
                fits(true).or_else(|| fits(false)).map(|at| at as u32)
            };

        let image = device
            .create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(FORMAT)
                    .extent(vk::Extent3D {
                        width: WIDTH,
                        height: HEIGHT,
                        depth: 1,
                    })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(
                        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
                    ),
                None,
            )
            .map_err(vk_error("image"))?;
        let needs = device.get_image_memory_requirements(image);
        let kind = find(
            needs.memory_type_bits,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::empty(),
        )
        .ok_or("no memory for the image")?;
        let image_memory = device
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(needs.size)
                    .memory_type_index(kind),
                None,
            )
            .map_err(vk_error("image memory"))?;
        device
            .bind_image_memory(image, image_memory, 0)
            .map_err(vk_error("image memory"))?;

        let buffer = device
            .create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(BYTES)
                    .usage(vk::BufferUsageFlags::TRANSFER_DST),
                None,
            )
            .map_err(vk_error("buffer"))?;
        let needs = device.get_buffer_memory_requirements(buffer);
        let kind = find(
            needs.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE
                | vk::MemoryPropertyFlags::HOST_COHERENT
                | vk::MemoryPropertyFlags::HOST_CACHED,
            // The computer's own memory, as the pictures that Toren shows.
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )
        .ok_or("no cached memory that both see")?;
        let buffer_memory = device
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(needs.size)
                    .memory_type_index(kind),
                None,
            )
            .map_err(vk_error("buffer memory"))?;
        device
            .bind_buffer_memory(buffer, buffer_memory, 0)
            .map_err(vk_error("buffer memory"))?;
        let pixels = device
            .map_memory(
                buffer_memory,
                0,
                vk::WHOLE_SIZE,
                vk::MemoryMapFlags::empty(),
            )
            .map_err(vk_error("map"))?
            .cast::<u8>();
        let pixels = pixels.cast_const();

        let attachment = [vk::AttachmentDescription::default()
            .format(FORMAT)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)];
        let reference = [vk::AttachmentReference {
            attachment: 0,
            layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        }];
        let subpass = [vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&reference)];
        let dependency = [vk::SubpassDependency::default()
            .src_subpass(0)
            .dst_subpass(vk::SUBPASS_EXTERNAL)
            .src_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
            .dst_stage_mask(vk::PipelineStageFlags::TRANSFER)
            .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)];
        let pass = device
            .create_render_pass(
                &vk::RenderPassCreateInfo::default()
                    .attachments(&attachment)
                    .subpasses(&subpass)
                    .dependencies(&dependency),
                None,
            )
            .map_err(vk_error("render pass"))?;
        let layers = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let view = [device
            .create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(FORMAT)
                    .subresource_range(layers),
                None,
            )
            .map_err(vk_error("view"))?];
        let target = device
            .create_framebuffer(
                &vk::FramebufferCreateInfo::default()
                    .render_pass(pass)
                    .attachments(&view)
                    .width(WIDTH)
                    .height(HEIGHT)
                    .layers(1),
                None,
            )
            .map_err(vk_error("framebuffer"))?;

        let shader = |bytes: &[u8]| {
            let code = ash::util::read_spv(&mut io::Cursor::new(bytes))
                .map_err(|error| error.to_string())?;
            device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
                .map_err(vk_error("shader"))
        };
        let stages = [
            (
                vk::ShaderStageFlags::VERTEX,
                shader(include_bytes!("picture.vert.spv"))?,
            ),
            (
                vk::ShaderStageFlags::FRAGMENT,
                shader(include_bytes!("picture.frag.spv"))?,
            ),
        ]
        .map(|(stage, module)| {
            vk::PipelineShaderStageCreateInfo::default()
                .stage(stage)
                .module(module)
                .name(c"main")
        });
        let push = [vk::PushConstantRange {
            stage_flags: vk::ShaderStageFlags::FRAGMENT,
            offset: 0,
            size: 12,
        }];
        let layout = device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push),
                None,
            )
            .map_err(vk_error("layout"))?;
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: vk::Extent2D {
                width: WIDTH,
                height: HEIGHT,
            },
        };
        let port = [vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: WIDTH as f32,
            height: HEIGHT as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        }];
        let areas = [area];
        let blend = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let pipeline = device
            .create_graphics_pipelines(
                vk::PipelineCache::null(),
                &[vk::GraphicsPipelineCreateInfo::default()
                    .stages(&stages)
                    .vertex_input_state(&vk::PipelineVertexInputStateCreateInfo::default())
                    .input_assembly_state(
                        &vk::PipelineInputAssemblyStateCreateInfo::default()
                            .topology(vk::PrimitiveTopology::TRIANGLE_LIST),
                    )
                    .viewport_state(
                        &vk::PipelineViewportStateCreateInfo::default()
                            .viewports(&port)
                            .scissors(&areas),
                    )
                    .rasterization_state(
                        &vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0),
                    )
                    .multisample_state(
                        &vk::PipelineMultisampleStateCreateInfo::default()
                            .rasterization_samples(vk::SampleCountFlags::TYPE_1),
                    )
                    .color_blend_state(
                        &vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend),
                    )
                    .layout(layout)
                    .render_pass(pass)],
                None,
            )
            .map_err(|(_, error)| format!("pipeline: {error:?}"))?[0];

        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .map_err(vk_error("pool"))?;
        let commands = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .command_buffer_count(1),
            )
            .map_err(vk_error("commands"))?[0];
        let fence = device
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .map_err(vk_error("fence"))?;
        let times = device
            .create_query_pool(
                &vk::QueryPoolCreateInfo::default()
                    .query_type(vk::QueryType::TIMESTAMP)
                    .query_count(3),
                None,
            )
            .map_err(vk_error("clock"))?;

        // One picture. Answers the card's own times for drawing and copying, in ms.
        let one = |frame: u32| -> Result<(f64, f64)> {
            device
                .begin_command_buffer(
                    commands,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(vk_error("begin"))?;
            if timed {
                device.cmd_reset_query_pool(commands, times, 0, 3);
                device.cmd_write_timestamp(commands, vk::PipelineStageFlags::TOP_OF_PIPE, times, 0);
            }
            device.cmd_begin_render_pass(
                commands,
                &vk::RenderPassBeginInfo::default()
                    .render_pass(pass)
                    .framebuffer(target)
                    .render_area(area),
                vk::SubpassContents::INLINE,
            );
            device.cmd_bind_pipeline(commands, vk::PipelineBindPoint::GRAPHICS, pipeline);
            let mut words = [0; 12];
            for (to, word) in
                words
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip([frame, steps, CHECKED_ROWS])
            {
                to.copy_from_slice(&word.to_ne_bytes());
            }
            device.cmd_push_constants(commands, layout, vk::ShaderStageFlags::FRAGMENT, 0, &words);
            device.cmd_draw(commands, 3, 1, 0, 0);
            device.cmd_end_render_pass(commands);
            if timed {
                device.cmd_write_timestamp(
                    commands,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    times,
                    1,
                );
            }
            let part = vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            };
            let copy = vk::BufferImageCopy::default()
                .image_subresource(part)
                .image_extent(vk::Extent3D {
                    width: WIDTH,
                    height: HEIGHT,
                    depth: 1,
                });
            device.cmd_copy_image_to_buffer(
                commands,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer,
                &[copy],
            );
            if timed {
                device.cmd_write_timestamp(
                    commands,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    times,
                    2,
                );
            }
            let seen = [vk::BufferMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .buffer(buffer)
                .size(vk::WHOLE_SIZE)];
            device.cmd_pipeline_barrier(
                commands,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[],
                &seen,
                &[],
            );
            device
                .end_command_buffer(commands)
                .map_err(vk_error("end"))?;
            let buffers = [commands];
            device
                .queue_submit(
                    queue,
                    &[vk::SubmitInfo::default().command_buffers(&buffers)],
                    fence,
                )
                .map_err(vk_error("submit"))?;
            device
                .wait_for_fences(&[fence], true, PATIENCE)
                .map_err(vk_error("wait"))?;
            device.reset_fences(&[fence]).map_err(vk_error("fence"))?;
            let mut at = [0u64; 3];
            if timed {
                device
                    .get_query_pool_results(
                        times,
                        0,
                        &mut at,
                        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                    )
                    .map_err(vk_error("clock"))?;
            }
            let ms = |from: u64, to: u64| {
                to.saturating_sub(from) as f64 * f64::from(limits.timestamp_period) / 1e6
            };
            Ok((ms(at[0], at[1]), ms(at[1], at[2])))
        };

        let row = |y: u32| {
            std::slice::from_raw_parts(pixels.add((y * WIDTH * 4) as usize), WIDTH as usize * 4)
        };
        let started = Instant::now();
        let (mut frames, mut wrong, mut half) = (0u32, 0u32, None);
        let (mut drawn, mut copied) = (0.0, 0.0);
        while started.elapsed() < DRAW_FOR {
            let (draw, copy) = one(frames)?;
            // The second half counts: the clock has been raised by then.
            if started.elapsed() > DRAW_FOR / 2 {
                half.get_or_insert((Instant::now(), frames));
                drawn += draw;
                copied += copy;
            }
            // One known row of each picture, another each time.
            let y = frames % CHECKED_ROWS;
            let right = row(y)
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .all(|(x, pixel)| *pixel == [x as u8, y as u8, frames as u8, 255]);
            wrong += u32::from(!right);
            frames += 1;
        }
        let (since, before) = half.ok_or("too slow: no picture in two seconds")?;
        let counted = f64::from(frames - before);
        let rate = (counted - 1.0).max(0.0) / since.elapsed().as_secs_f64();
        // Something was drawn below the known rows too.
        let mut seen = std::collections::HashSet::new();
        for y in (CHECKED_ROWS..HEIGHT).step_by(37) {
            seen.extend(
                row(y)
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .step_by(31)
                    .map(|pixel| [pixel[0], pixel[1], pixel[2]]),
            );
        }
        if let Some(path) = picture {
            let mut out =
                io::BufWriter::new(std::fs::File::create(path).map_err(|error| error.to_string())?);
            let mut save = || {
                writeln!(out, "P6 {WIDTH} {HEIGHT} 255")?;
                for y in 0..HEIGHT {
                    for pixel in row(y).as_chunks::<4>().0.iter() {
                        out.write_all(&pixel[..3])?;
                    }
                }
                out.flush()
            };
            save().map_err(|error: io::Error| error.to_string())?;
        }
        let measured = format!(
            "{rate:.1} pictures/s, draw {:.2} ms, copy {:.2} ms, {} MiB, {frames} pictures, {wrong} wrong",
            drawn / counted,
            copied / counted,
            own >> 20
        );
        if wrong > 0 || seen.len() < 100 {
            return Err(format!("{measured}, {} colours", seen.len()));
        }
        Ok(measured)
    }
}

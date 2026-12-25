// No display connection, surface, or window. Runs the production transfer and
// color conversion code on real offscreen VkImages with validation enabled.
#include "layer.cpp"
#include <cassert>
#include <iostream>

static unsigned validation_errors = 0;
static VKAPI_ATTR VkBool32 VKAPI_CALL validation(VkDebugUtilsMessageSeverityFlagBitsEXT severity,
                                                 VkDebugUtilsMessageTypeFlagsEXT,
                                                 const VkDebugUtilsMessengerCallbackDataEXT *data,
                                                 void *) {
    if (severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT) {
        ++validation_errors;
        std::cerr << data->pMessage << "\n";
    }
    return VK_FALSE;
}
static void check(VkResult r) {
    if (r != VK_SUCCESS)
        throw std::runtime_error("Vulkan error " + std::to_string(r));
}
static void expect(bool value, const char *what) {
    if (!value)
        throw std::runtime_error(what);
}
// Drive the real present hook with a stand-in for the presentation engine.
static unsigned gpu_waits = 0;
static VKAPI_ATTR VkResult VKAPI_CALL fake_present(VkQueue queue, const VkPresentInfoKHR *info) {
    std::vector<VkPipelineStageFlags> stages(info->waitSemaphoreCount,
                                             VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    VkSubmitInfo submit{VK_STRUCTURE_TYPE_SUBMIT_INFO};
    submit.waitSemaphoreCount = info->waitSemaphoreCount;
    submit.pWaitSemaphores = info->pWaitSemaphores;
    submit.pWaitDstStageMask = stages.data();
    return vkQueueSubmit(queue, 1, &submit, VK_NULL_HANDLE);
}
static VKAPI_ATTR void VKAPI_CALL destroy_swapchain(VkDevice, VkSwapchainKHR,
                                                    const VkAllocationCallbacks *) {}
static void test_present_hook(std::shared_ptr<wffp::Device> d, VkQueue queue, uint32_t family) {
    constexpr unsigned images = 2;
    constexpr uint64_t request = 1000;
    auto device = d->handle;
    d->QueuePresentKHR = fake_present;
    d->DestroySwapchainKHR = destroy_swapchain;
    wffp::devices[device] = d;
    wffp::queues.insert_or_assign(queue, wffp::Queue{d, family});
    auto s = std::make_shared<wffp::Swapchain>();
    s->device = d;
    s->extent = {640, 360};
    s->format = VK_FORMAT_R8G8B8A8_UNORM;
    s->space = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    s->enabled = true;
    auto swapchain = reinterpret_cast<VkSwapchainKHR>(uint64_t(1));
    wffp::swaps[swapchain] = s;

    VkSemaphoreCreateInfo si{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    VkDeviceMemory memory[images];
    VkSemaphore rendered[images];
    std::unique_ptr<wffp::Transfer> render[images];
    for (unsigned i = 0; i < images; ++i) {
        VkImageCreateInfo ii{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
        ii.imageType = VK_IMAGE_TYPE_2D;
        ii.format = s->format;
        ii.extent = {s->extent.width, s->extent.height, 1};
        ii.mipLevels = ii.arrayLayers = 1;
        ii.samples = VK_SAMPLE_COUNT_1_BIT;
        ii.usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
        s->images.emplace_back();
        check(vkCreateImage(device, &ii, nullptr, &s->images[i]));
        VkMemoryRequirements req;
        vkGetImageMemoryRequirements(device, s->images[i], &req);
        VkMemoryAllocateInfo mi{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
        mi.allocationSize = req.size;
        while (!(req.memoryTypeBits & (1u << mi.memoryTypeIndex)))
            ++mi.memoryTypeIndex;
        check(vkAllocateMemory(device, &mi, nullptr, &memory[i]));
        check(vkBindImageMemory(device, s->images[i], memory[i], 0));
        s->ready.emplace_back();
        check(vkCreateSemaphore(device, &si, nullptr, &s->ready[i]));
        check(vkCreateSemaphore(device, &si, nullptr, &rendered[i]));
        render[i] = std::make_unique<wffp::Transfer>(*d);
        render[i]->init(family, 4);
    }
    // One frame of a game that clears the image to gray.
    auto present = [&](uint32_t i, bool enabled = true) {
        auto &t = *render[i];
        t.begin();
        t.barrier(s->images[i], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
        VkClearColorValue gray{{.5f, .5f, .5f, 1.f}};
        VkImageSubresourceRange range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vkCmdClearColorImage(t.cmd, s->images[i], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &gray, 1,
                             &range);
        t.barrier(s->images[i], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                  VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);
        t.submit(queue, 0, nullptr, rendered[i]);
        VkPresentInfoKHR info{VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
        info.waitSemaphoreCount = 1;
        info.pWaitSemaphores = &rendered[i];
        info.swapchainCount = 1;
        info.pSwapchains = &swapchain;
        info.pImageIndices = &i;
        check(wffpQueuePresentKHR(queue, &info));
        expect(s->enabled == enabled, "present hook changed whether the HUD is enabled");
    };
    // Compare one pixel inside the HUD and one outside it.
    auto shows = [&](uint32_t i, std::array<uint8_t, 3> hud) {
        check(vkQueueWaitIdle(queue));
        wffp::Transfer t(*d);
        t.init(family, 8);
        t.begin();
        t.barrier(s->images[i], VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                  VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
        VkBufferImageCopy copies[2]{};
        for (unsigned k = 0; k < 2; ++k) {
            copies[k].bufferOffset = k * 4;
            copies[k].imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
            copies[k].imageOffset = {k ? 5 : 20, 20, 0};
            copies[k].imageExtent = {1, 1, 1};
        }
        vkCmdCopyImageToBuffer(t.cmd, s->images[i], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, t.buffer,
                               2, copies);
        t.host_barrier();
        t.barrier(s->images[i], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                  VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);
        t.submit(queue, 0, nullptr);
        t.wait();
        for (unsigned k = 0; k < 3; ++k)
            if (std::abs(t.mapped[k] - hud[k]) > 1 || std::abs(t.mapped[4 + k] - 128) > 1)
                return false;
        return true;
    };
    auto write_hud = [&](std::array<uint8_t, 3> color, uint32_t size) {
        std::vector<uint8_t> out{'W', 'F', 'H', '1'};
        for (uint32_t value : {10u, 10u, size, size, s->extent.width, s->extent.height})
            wffp::put32(out, value);
        for (unsigned i = 0; i < size * size; ++i)
            out.insert(out.end(), {color[0], color[1], color[2], 255});
        wffp::atomic_write(wffp::pidfile("hud"), out.data(), out.size());
    };
    constexpr std::array<uint8_t, 3> gray{128, 128, 128}, red{255, 0, 0}, green{0, 255, 0};

    auto frame = wffp::pidfile("frame");
    std::filesystem::remove(frame);
    wffp::counter(wffp::file("capture"), request);
    write_hud(red, 32);
    // While the GPU is busy with the first frames, the hook must neither wait nor hand
    // over the unfinished capture.
    d->GetFenceStatus = [](VkDevice, VkFence) { return VK_NOT_READY; };
    d->WaitForFences = [](VkDevice device, uint32_t count, const VkFence *fences, VkBool32 all,
                          uint64_t timeout) {
        ++gpu_waits;
        return vkWaitForFences(device, count, fences, all, timeout);
    };
    for (unsigned i = 0; i < images; ++i)
        present(i);
    expect(gpu_waits == 0, "present hook waited for the GPU");
    expect(!std::filesystem::exists(frame), "unfinished capture was handed over");
    d->load();
    d->QueuePresentKHR = fake_present;
    d->DestroySwapchainKHR = destroy_swapchain;
    expect(shows(0, red) && shows(1, red), "HUD missing after an asynchronous present");
    present(0);
    {
        std::ifstream capture(frame, std::ios::binary);
        std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(capture)), {});
        expect(bytes.size() > 24 && wffp::le32(bytes.data() + 12) == request,
               "a later present should deliver the capture");
    }

    // An unchanged HUD keeps its resources; a new one reaches every image.
    auto version = s->hud.version;
    auto buffer = s->composites.at(s->images[0])->t.buffer;
    present(1);
    present(0);
    expect(s->hud.version == version && s->composites.at(s->images[0])->t.buffer == buffer,
           "unchanged HUD was loaded again");
    for (auto [color, size] : {std::pair{green, 32u}, std::pair{red, 64u}, std::pair{green, 16u}}) {
        write_hud(color, size);
        for (unsigned i = 0; i < images; ++i) {
            present(i);
            expect(shows(i, color), "replaced HUD was not shown");
        }
    }

    std::filesystem::remove(wffp::pidfile("hud"));
    for (unsigned i = 0; i < images; ++i) {
        present(i);
        expect(shows(i, gray), "closed HUD is still shown");
    }
    expect(s->composites.empty() && !s->readback, "closed HUD kept its GPU memory");

    // The title is sampled at the interval the CLI asks for, again without waiting.
    auto title = wffp::pidfile("title");
    wffp::counter(wffp::file("watch"), 10000);
    s->next_title = {};
    present(0);
    expect(s->readback && s->readback->pending, "title was not sampled");
    auto sampled = s->next_title;
    render[1]->wait(); // This test's own frame, which it is about to draw again.
    d->GetFenceStatus = [](VkDevice, VkFence) { return VK_NOT_READY; };
    d->WaitForFences = [](VkDevice device, uint32_t count, const VkFence *fences, VkBool32 all,
                          uint64_t timeout) {
        ++gpu_waits;
        return vkWaitForFences(device, count, fences, all, timeout);
    };
    s->next_title = {};
    present(1);
    expect(gpu_waits == 0 && !std::filesystem::exists(title),
           "a new title sample must not wait for the last one");
    d->load();
    d->QueuePresentKHR = fake_present;
    d->DestroySwapchainKHR = destroy_swapchain;
    s->next_title = sampled;
    check(vkQueueWaitIdle(queue));
    present(0);
    expect(std::filesystem::exists(title), "a later present should deliver the title");
    expect(s->readback && !s->readback->pending, "title sampled too early, or its buffer lost");
    std::filesystem::remove(wffp::file("watch"));
    s->next_title = {};
    present(1);
    expect(!s->readback, "titles are still sampled after the CLI stopped asking");

    // Running out of memory while showing a capture's HUD costs the HUD, not the capture.
    std::filesystem::remove(frame);
    wffp::counter(wffp::file("capture"), request + 1);
    write_hud(red, 32);
    auto create_pool = d->CreateDescriptorPool;
    d->CreateDescriptorPool = [](VkDevice, const VkDescriptorPoolCreateInfo *,
                                 const VkAllocationCallbacks *, VkDescriptorPool *) {
        return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    };
    present(0, false);
    d->CreateDescriptorPool = create_pool;
    expect(std::filesystem::exists(frame), "failed HUD lost its capture");
    expect(shows(0, gray), "failed HUD changed the frame");
    expect(s->composites.empty() && !s->readback, "disabled HUD kept its GPU memory");
    s->enabled = true;

    // Resources still in use when the HUD was last shown go away with the swapchain.
    present(0);
    check(vkQueueWaitIdle(queue)); // As games do, so that no present uses the semaphores.
    wffpDestroySwapchainKHR(device, swapchain, nullptr);
    expect(s->composites.empty() && s->ready.empty(), "swapchain resources leaked");
    std::filesystem::remove(wffp::pidfile("hud"));
    std::filesystem::remove(wffp::file("capture"));
    check(vkQueueWaitIdle(queue));
    for (unsigned i = 0; i < images; ++i) {
        render[i].reset();
        vkDestroySemaphore(device, rendered[i], nullptr);
        vkDestroyImage(device, s->images[i], nullptr);
        vkFreeMemory(device, memory[i], nullptr);
    }
    std::cout << "Asynchronous present hook passed.\n";
}
int main() try {
    setenv("WFFP_GAME_SHORTCUT", "none", 1);
    unsetenv("DISPLAY");
    unsetenv("WAYLAND_DISPLAY");
    char dir[] = "/tmp/wffp-test-XXXXXX";
    expect(mkdtemp(dir) != nullptr, "temp dir");
    setenv("WFFP_SESSION", dir, 1);
    auto log_path = wffp::file("hud.log");
    setenv("WFFP_LOG_FILE", log_path.c_str(), 1);
    wffp::log("first test message");
    wffp::log("second test message");
    {
        std::ifstream input(log_path);
        std::string contents((std::istreambuf_iterator<char>(input)), {});
        expect(contents == "wffp-hud: first test message\nwffp-hud: second test message\n",
               "layer log should append and flush each message");
    }
    log_path = wffp::file("missing/hud.log");
    setenv("WFFP_LOG_FILE", log_path.c_str(), 1);
    wffp::log("unwritable log must not stop the game");
    unsetenv("WFFP_LOG_FILE");
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.apiVersion = VK_API_VERSION_1_1;
    const char *layer = "VK_LAYER_KHRONOS_validation";
    const char *extensions[] = {VK_EXT_DEBUG_UTILS_EXTENSION_NAME, VK_KHR_SURFACE_EXTENSION_NAME};
    VkDebugUtilsMessengerCreateInfoEXT debug{
        VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT};
    debug.messageSeverity = VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT;
    debug.messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT |
                        VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT |
                        VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT;
    debug.pfnUserCallback = validation;
    VkInstanceCreateInfo ci{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ci.pApplicationInfo = &app;
    ci.enabledLayerCount = 1;
    ci.ppEnabledLayerNames = &layer;
    ci.enabledExtensionCount = 2;
    ci.ppEnabledExtensionNames = extensions;
    ci.pNext = &debug;
    VkInstance instance;
    check(vkCreateInstance(&ci, nullptr, &instance));
    VkDebugUtilsMessengerEXT messenger;
    check(reinterpret_cast<PFN_vkCreateDebugUtilsMessengerEXT>(vkGetInstanceProcAddr(
        instance, "vkCreateDebugUtilsMessengerEXT"))(instance, &debug, nullptr, &messenger));
    uint32_t n = 0;
    check(vkEnumeratePhysicalDevices(instance, &n, nullptr));
    expect(n > 0, "no Vulkan device");
    std::vector<VkPhysicalDevice> physicals(n);
    check(vkEnumeratePhysicalDevices(instance, &n, physicals.data()));
    VkPhysicalDevice physical = physicals[0];
    uint32_t count = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &count, nullptr);
    std::vector<VkQueueFamilyProperties> props(count);
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &count, props.data());
    uint32_t family = 0;
    while (family < count && !(props[family].queueFlags & VK_QUEUE_GRAPHICS_BIT))
        ++family;
    expect(family < count, "no graphics queue");
    float priority = 1;
    VkDeviceQueueCreateInfo qi{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qi.queueFamilyIndex = family;
    qi.queueCount = 1;
    qi.pQueuePriorities = &priority;
    VkDeviceCreateInfo di{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    di.queueCreateInfoCount = 1;
    di.pQueueCreateInfos = &qi;
    const char *swapchain = VK_KHR_SWAPCHAIN_EXTENSION_NAME; // For the present layout.
    di.enabledExtensionCount = 1;
    di.ppEnabledExtensionNames = &swapchain;
    VkDevice handle;
    check(vkCreateDevice(physical, &di, nullptr, &handle));
    VkQueue queue;
    vkGetDeviceQueue(handle, family, 0, &queue);
    auto d = std::make_shared<wffp::Device>();
    d->handle = handle;
    d->physical = physical;
    d->gdpa = vkGetDeviceProcAddr;
    d->load();
    vkGetPhysicalDeviceMemoryProperties(physical, &d->memory);
    d->families = props;
    wffp::Queue q{d, family};
    test_present_hook(d, queue, family);
    const std::pair<VkFormat, VkColorSpaceKHR> cases[] = {
        {VK_FORMAT_R8G8B8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_R8G8B8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_B8G8R8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
        {VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT},
        {VK_FORMAT_A2R10G10B10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT},
        {VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_COLOR_SPACE_PASS_THROUGH_EXT},
        {VK_FORMAT_A2R10G10B10_UNORM_PACK32, VK_COLOR_SPACE_PASS_THROUGH_EXT},
        {VK_FORMAT_R16G16B16A16_SFLOAT, VK_COLOR_SPACE_PASS_THROUGH_EXT},
        {VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_PASS_THROUGH_EXT},
        {VK_FORMAT_R16G16B16A16_SFLOAT, VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT}};
    uint64_t request = 0;
    for (auto [format, declared_space] : cases)
        for (auto extent : {VkExtent2D{640, 360}, VkExtent2D{1920, 1080}, VkExtent2D{3840, 2160},
                            VkExtent2D{3440, 1440}}) {
            // Exercise fractional UI scales and ultrawide centering in the real
            // transfer path, rather than only in the Rust protocol simulation.
            float ui = extent.width == 1920 ? .8f : 1.f;
            setenv("WFFP_GAME_UI_SCALE", extent.width == 1920 ? "0.8" : "1", 1);
            auto space = wffp::resolve_space(format, declared_space, "auto", true);
            ++request;
            unsigned stride = wffp::pixel_size(format);
            size_t pixels = size_t(extent.width) * extent.height;
            wffp::Swapchain s;
            s.device = d;
            s.extent = extent;
            s.format = format;
            s.space = space;
            {
                auto regions = wffp::capture_regions(s, request);
                float scale = extent.height / 1080.f * ui;
                auto contains = [](const wffp::CaptureRegion &r, uint32_t x, uint32_t y,
                                   uint32_t w, uint32_t h) {
                    return r.x <= x && r.y <= y && r.x + r.w >= x + w && r.y + r.h >= y + h;
                };
                expect(regions.size() == 3, "missing OCR regions");
                expect(contains(regions[0], uint32_t(105.f * scale) - 1,
                                uint32_t(85.f * scale), 3, 3), "missing theme reference pixels");
                expect(contains(regions[1], uint32_t(187.5f * scale), uint32_t(45.f * scale),
                                uint32_t(675.f * scale), uint32_t(45.f * scale)),
                       "missing header pixels");
                expect(contains(regions[2], uint32_t(extent.width / 2.f - 960.f * scale / 2.f),
                                uint32_t(220.f * scale + 240.f * scale - 48.f * scale),
                                uint32_t(960.f * scale), uint32_t(48.f * scale)),
                       "missing reward text pixels");
                for (unsigned slots : {3u, 4u}) {
                    auto corners = wffp::capture_regions(s, request, slots);
                    expect(corners.size() == slots, "missing selection marker");
                    for (unsigned i = 0; i < slots; ++i) {
                        float right = extent.width / 2.f + (i + 1.f - slots / 2.f) * 240.f * scale;
                        expect(contains(corners[i], uint32_t(right - 32.f * scale),
                                        uint32_t(222.f * scale), uint32_t(30.f * scale),
                                        uint32_t(30.f * scale)), "misaligned selection marker");
                    }
                }
            }
            VkImageCreateInfo ii{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
            ii.imageType = VK_IMAGE_TYPE_2D;
            ii.format = format;
            ii.extent = {extent.width, extent.height, 1};
            ii.mipLevels = 1;
            ii.arrayLayers = 1;
            ii.samples = VK_SAMPLE_COUNT_1_BIT;
            ii.tiling = VK_IMAGE_TILING_OPTIMAL;
            ii.usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
            ii.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
            VkImage image;
            check(vkCreateImage(handle, &ii, nullptr, &image));
            VkMemoryRequirements req;
            vkGetImageMemoryRequirements(handle, image, &req);
            uint32_t type = 0;
            while (!(req.memoryTypeBits & (1u << type)))
                ++type;
            VkMemoryAllocateInfo mi{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
            mi.allocationSize = req.size;
            mi.memoryTypeIndex = type;
            VkDeviceMemory memory;
            check(vkAllocateMemory(handle, &mi, nullptr, &memory));
            check(vkBindImageMemory(handle, image, memory, 0));
            {
                wffp::Transfer upload(*d);
                upload.init(family, pixels * stride);
                std::vector<uint8_t> original(pixels * stride, 255);
                for (size_t i = 0; i < pixels; ++i)
                    wffp::encode(original.data() + i * stride,
                                 {30.f + float(i % extent.width % 100),
                                  50.f + float(i / extent.width % 100), 150.f}, format, space);
                std::memcpy(upload.mapped, original.data(), original.size());
                upload.begin();
                upload.barrier(image, VK_IMAGE_LAYOUT_UNDEFINED,
                               VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
                VkBufferImageCopy region{};
                region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                region.imageExtent = {extent.width, extent.height, 1};
                d->CmdCopyBufferToImage(upload.cmd, upload.buffer, image,
                                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);
                upload.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                               VK_IMAGE_LAYOUT_GENERAL);
                VkSemaphoreCreateInfo si{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
                VkSemaphore gate, done;
                check(vkCreateSemaphore(handle, &si, nullptr, &gate));
                check(vkCreateSemaphore(handle, &si, nullptr, &done));
                upload.submit(queue, 0, nullptr, gate);
                wffp::Hud hud;
                hud.x = 31;
                hud.y = 27;
                hud.w = 96;
                hud.h = 24;
                hud.frame_w = extent.width;
                hud.frame_h = extent.height;
                hud.pixels.resize(size_t(hud.w) * hud.h * 4);
                for (size_t i = 0; i < hud.pixels.size(); i += 4) {
                    hud.pixels[i] = 255;
                    hud.pixels[i + 1] = 180;
                    hud.pixels[i + 2] = 80;
                    hud.pixels[i + 3] = 128;
                }
                auto start = std::chrono::steady_clock::now();
                wffp::process(s, image, q, queue, 1, &gate, done, hud, true, request,
                              VK_IMAGE_LAYOUT_GENERAL);
                std::cout << "format " << format << " " << extent.width << "x" << extent.height
                          << " capture+blend "
                          << std::chrono::duration<double, std::milli>(
                                 std::chrono::steady_clock::now() - start)
                                 .count()
                          << "ms\n";
                upload.begin();
                upload.barrier(image, VK_IMAGE_LAYOUT_GENERAL,
                               VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
                d->CmdCopyImageToBuffer(upload.cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                                        upload.buffer, 1, &region);
                upload.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                               VK_IMAGE_LAYOUT_GENERAL);
                upload.submit(queue, 1, &done);
                upload.wait();
                wffp::collect_readback(s, true);
                for (uint32_t y = 0; y < extent.height; ++y)
                    for (uint32_t x = 0; x < extent.width; ++x) {
                        size_t offset = (size_t(y) * extent.width + x) * stride;
                        if (x >= hud.x && x < hud.x + hud.w && y >= hud.y && y < hud.y + hud.h) {
                            auto before = wffp::decode(original.data() + offset, format, space);
                            auto after = wffp::decode(upload.mapped + offset, format, space);
                            for (int k = 0; k < 3; ++k) {
                                float expected =
                                    before[k] * (1 - 128.f / 255) +
                                    wffp::linear(hud.pixels[k] / 255.f) * 203.f * (128.f / 255);
                                expect(std::abs(after[k] - expected) < 2.f,
                                       "linear light blend mismatch");
                            }
                        } else
                            expect(!std::memcmp(original.data() + offset, upload.mapped + offset,
                                                stride),
                                   "pixels outside HUD changed");
                    }
                std::ifstream capture(wffp::pidfile("frame"), std::ios::binary);
                std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(capture)), {});
                expect(bytes.size() >= 24 && bytes.size() < pixels * 4 / 10,
                       "capture should transfer less than 10% of the frame");
                expect(!std::memcmp(bytes.data(), "WFF2", 4), "frame magic");
                expect(wffp::le32(bytes.data() + 4) == extent.width &&
                           wffp::le32(bytes.data() + 8) == extent.height,
                       "capture lost original dimensions");
                expect(wffp::le32(bytes.data() + 20) == 3, "reward capture region count");
                std::vector<uint8_t> expected(pixels * 4);
                wffp::to_sdr(original.data(), expected.data(), pixels, format, space, 203);
                size_t offset = 24;
                for (unsigned i = 0; i < 3; ++i) {
                    expect(bytes.size() - offset >= 16, "missing region header");
                    auto x = wffp::le32(bytes.data() + offset);
                    auto y = wffp::le32(bytes.data() + offset + 4);
                    auto w = wffp::le32(bytes.data() + offset + 8);
                    auto h = wffp::le32(bytes.data() + offset + 12);
                    expect(w && h && x + w <= extent.width && y + h <= extent.height,
                           "invalid capture region");
                    offset += 16;
                    expect(bytes.size() - offset >= size_t(w) * h * 4, "missing region pixels");
                    for (unsigned row = 0; row < h; ++row)
                        expect(!std::memcmp(bytes.data() + offset + size_t(row) * w * 4,
                                            expected.data() + (size_t(y + row) * extent.width + x) * 4,
                                            size_t(w) * 4),
                               "region pixels changed or include HUD");
                    offset += size_t(w) * h * 4;
                }
                expect(offset == bytes.size(), "unexpected region payload");
                // Exercise rectangle-only path and semaphore reuse without a capture.
                wffp::process(s, image, q, queue, 0, nullptr, done, hud, false, request,
                              VK_IMAGE_LAYOUT_GENERAL);
                VkSubmitInfo consume{VK_STRUCTURE_TYPE_SUBMIT_INFO};
                VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
                consume.waitSemaphoreCount = 1;
                consume.pWaitSemaphores = &done;
                consume.pWaitDstStageMask = &stage;
                check(vkQueueSubmit(queue, 1, &consume, VK_NULL_HANDLE));
                check(vkQueueWaitIdle(queue));
                // Selection readback has a separate destination and keeps the HUD composed.
                wffp::process(s, image, q, queue, 0, nullptr, done, hud, true, request,
                              VK_IMAGE_LAYOUT_GENERAL, nullptr, 4);
                check(vkQueueSubmit(queue, 1, &consume, VK_NULL_HANDLE));
                check(vkQueueWaitIdle(queue));
                wffp::collect_readback(s, true);
                std::ifstream choice(wffp::pidfile("choice"), std::ios::binary);
                std::vector<uint8_t> markers((std::istreambuf_iterator<char>(choice)), {});
                expect(markers.size() >= 24 && markers.size() < bytes.size() &&
                           wffp::le32(markers.data() + 20) == 4,
                       "selection capture should contain only the four corners");
                // The title is a small picture of its own, made of every nth pixel.
                wffp::process(s, image, q, queue, 0, nullptr, done, hud, true, request,
                              VK_IMAGE_LAYOUT_GENERAL, nullptr, 0, true);
                check(vkQueueSubmit(queue, 1, &consume, VK_NULL_HANDLE));
                check(vkQueueWaitIdle(queue));
                wffp::collect_readback(s, true);
                {
                    std::ifstream input(wffp::pidfile("title"), std::ios::binary);
                    std::vector<uint8_t> title((std::istreambuf_iterator<char>(input)), {});
                    uint32_t step = wffp::title_step(s), field[6];
                    expect(title.size() > 40 && title.size() < 140000, "title sample size");
                    for (int i = 0; i < 6; ++i)
                        field[i] = wffp::le32(title.data() + (i < 2 ? 4 + i * 4 : 16 + i * 4));
                    auto [fw, fh, x, y, w, h] = field;
                    expect(fw == extent.width / step && fh == extent.height / step &&
                               x + w <= fw && y + h <= fh && title.size() == 40 + size_t(w) * h * 4,
                           "invalid title sample");
                    auto source = wffp::capture_regions(s, request, 0, true).at(0);
                    for (uint32_t row = 0; row < h; ++row)
                        for (uint32_t column = 0; column < w; ++column) {
                            uint32_t px = source.x + column * step, py = source.y + row * step;
                            if (px < hud.x + hud.w && py < hud.y + hud.h)
                                continue; // Composed by the calls above.
                            expect(!std::memcmp(title.data() + 40 + (size_t(row) * w + column) * 4,
                                                expected.data() +
                                                    (size_t(py) * extent.width + px) * 4,
                                                4),
                                   "title pixels changed");
                        }
                }
                // Exercise the CPU fallback without creating a display or surface.
                auto flags = d->families[family].queueFlags;
                d->families[family].queueFlags &= ~VK_QUEUE_COMPUTE_BIT;
                // Theme-only capture on the CPU fallback must still signal the
                // present semaphore after composing a visible HUD.
                wffp::counter(wffp::file("test-capture"), request);
                wffp::process(s, image, q, queue, 0, nullptr, done, hud, true, request,
                              VK_IMAGE_LAYOUT_GENERAL);
                check(vkQueueSubmit(queue, 1, &consume, VK_NULL_HANDLE));
                check(vkQueueWaitIdle(queue));
                wffp::collect_readback(s, true);
                std::ifstream theme_capture(wffp::pidfile("frame"), std::ios::binary);
                std::vector<uint8_t> theme_bytes((std::istreambuf_iterator<char>(theme_capture)), {});
                expect(theme_bytes.size() < bytes.size() &&
                           wffp::le32(theme_bytes.data() + 20) == 1,
                       "theme capture should contain only the title");
                std::filesystem::remove(wffp::file("test-capture"));
                d->families[family].queueFlags = flags;
                s.release();
                vkDestroySemaphore(handle, gate, nullptr);
                vkDestroySemaphore(handle, done, nullptr);
            }
            vkDestroyImage(handle, image, nullptr);
            vkFreeMemory(handle, memory, nullptr);
        }
    // Independent transfer-function and scRGB range checks, beyond round-trips.
    expect(std::abs(wffp::pq_decode(.5080784f) - 100.f) < .1f, "PQ reference 100 nits");
    uint8_t fp[8] = {};
    wffp::encode(fp, {-8.f, 400.f, 1000.f}, VK_FORMAT_R16G16B16A16_SFLOAT,
                 VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT);
    auto decoded =
        wffp::decode(fp, VK_FORMAT_R16G16B16A16_SFLOAT, VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT);
    expect(std::abs(decoded[0] + 8) < .1f && decoded[2] > 999, "scRGB range lost");
    d->destroy_compositor();
    vkDestroyDevice(handle, nullptr);
    reinterpret_cast<PFN_vkDestroyDebugUtilsMessengerEXT>(vkGetInstanceProcAddr(
        instance, "vkDestroyDebugUtilsMessengerEXT"))(instance, messenger, nullptr);
    vkDestroyInstance(instance, nullptr);
    wffp::fs::remove_all(dir);
    expect(validation_errors == 0, "Vulkan validation errors");
    std::cout << "All offscreen capture, SDR/HDR compositing, resize, and synchronization checks "
                 "passed.\n";
} catch (const std::exception &e) {
    std::cerr << e.what() << "\n";
    return 1;
}

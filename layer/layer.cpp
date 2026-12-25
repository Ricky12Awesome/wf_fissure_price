// 32-bit games: without this, stat fails for files with large inode numbers.
#define _FILE_OFFSET_BITS 64
#define VK_USE_PLATFORM_WAYLAND_KHR
#include "pixels.hpp"
#include "cursor.hpp"
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <sstream>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>
#include <vulkan/vk_layer.h>
#include <xcb/xfixes.h>
#include "composite.hpp"

namespace wffp {
namespace fs = std::filesystem;
struct VulkanError : std::runtime_error {
    VkResult result;
    explicit VulkanError(VkResult r)
        : std::runtime_error("Vulkan transfer failed: " + std::to_string(r)), result(r) {}
};
struct Instance {
    VkInstance handle{};
    PFN_vkGetInstanceProcAddr gipa{};
    PFN_vkGetPhysicalDeviceMemoryProperties memory{};
    PFN_vkGetPhysicalDeviceQueueFamilyProperties queues{};
    PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR caps{};
};
#define DEVICE_FUNCTIONS(X)                                                                        \
    X(DestroyDevice)                                                                               \
    X(GetDeviceQueue) X(GetDeviceQueue2) X(CreateSwapchainKHR) X(DestroySwapchainKHR)              \
        X(GetSwapchainImagesKHR) X(QueuePresentKHR) X(CreateBuffer) X(DestroyBuffer)               \
            X(GetBufferMemoryRequirements) X(AllocateMemory) X(FreeMemory) X(BindBufferMemory)     \
                X(MapMemory) X(UnmapMemory) X(CreateCommandPool) X(DestroyCommandPool)             \
                    X(AllocateCommandBuffers) X(ResetCommandPool) X(BeginCommandBuffer)            \
                        X(EndCommandBuffer) X(CreateFence) X(DestroyFence) X(ResetFences)          \
                            X(WaitForFences) X(GetFenceStatus) X(CreateSemaphore)                  \
                                X(DestroySemaphore) X(QueueSubmit)                                 \
                                X(DeviceWaitIdle) X(CmdPipelineBarrier) X(CmdCopyImageToBuffer)    \
                                    X(CmdCopyBufferToImage) X(CreateDescriptorSetLayout)           \
                                        X(DestroyDescriptorSetLayout) X(CreatePipelineLayout)      \
                                            X(DestroyPipelineLayout) X(CreateShaderModule)         \
                                                X(DestroyShaderModule) X(CreateComputePipelines)   \
                                                    X(DestroyPipeline) X(CreateDescriptorPool)     \
                                                        X(DestroyDescriptorPool)                   \
                                                            X(AllocateDescriptorSets)              \
                                                                X(UpdateDescriptorSets)            \
                                                                    X(CmdBindPipeline)             \
                                                                        X(CmdBindDescriptorSets)   \
                                                                            X(CmdPushConstants)    \
                                                                                X(CmdDispatch)
struct Device {
    VkDevice handle{};
    VkPhysicalDevice physical{};
    std::shared_ptr<Instance> instance;
    PFN_vkGetDeviceProcAddr gdpa{};
    PFN_vkSetDeviceLoaderData loader_data{};
    VkPhysicalDeviceMemoryProperties memory{};
    std::vector<VkQueueFamilyProperties> families;
    std::set<std::string> swapchain_rejections;
#define FIELD(n) PFN_vk##n n{};
    DEVICE_FUNCTIONS(FIELD)
#undef FIELD
    VkDescriptorSetLayout descriptor_layout{};
    VkPipelineLayout pipeline_layout{};
    VkPipeline pipeline{};
    void destroy_compositor() {
        if (pipeline)
            DestroyPipeline(handle, pipeline, nullptr);
        if (pipeline_layout)
            DestroyPipelineLayout(handle, pipeline_layout, nullptr);
        if (descriptor_layout)
            DestroyDescriptorSetLayout(handle, descriptor_layout, nullptr);
        pipeline = {};
        pipeline_layout = {};
        descriptor_layout = {};
    }
    void create_compositor() {
        if (pipeline)
            return;
        destroy_compositor();
        auto check = [](VkResult r) {
            if (r != VK_SUCCESS)
                throw VulkanError(r);
        };
        VkDescriptorSetLayoutBinding binding{0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1,
                                             VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
        VkDescriptorSetLayoutCreateInfo di{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
        di.bindingCount = 1;
        di.pBindings = &binding;
        check(CreateDescriptorSetLayout(handle, &di, nullptr, &descriptor_layout));
        VkPushConstantRange range{VK_SHADER_STAGE_COMPUTE_BIT, 0, 20};
        VkPipelineLayoutCreateInfo li{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        li.setLayoutCount = 1;
        li.pSetLayouts = &descriptor_layout;
        li.pushConstantRangeCount = 1;
        li.pPushConstantRanges = &range;
        check(CreatePipelineLayout(handle, &li, nullptr, &pipeline_layout));
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = sizeof(wffp_composite);
        mi.pCode = wffp_composite;
        VkShaderModule module{};
        check(CreateShaderModule(handle, &mi, nullptr, &module));
        VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    nullptr,
                    0,
                    VK_SHADER_STAGE_COMPUTE_BIT,
                    module,
                    "main",
                    nullptr};
        ci.layout = pipeline_layout;
        auto result = CreateComputePipelines(handle, VK_NULL_HANDLE, 1, &ci, nullptr, &pipeline);
        DestroyShaderModule(handle, module, nullptr);
        check(result);
    }
    void load() {
#define LOAD(n) n = reinterpret_cast<PFN_vk##n>(gdpa(handle, "vk" #n));
        DEVICE_FUNCTIONS(LOAD)
#undef LOAD
    }
};
// A buffer with the commands and fence of one GPU operation at a time. It is reused
// between frames: only starting the next operation waits for the previous one.
struct Transfer {
    Device &d;
    uint32_t family = UINT32_MAX;
    size_t capacity = 0;
    bool pending = false;
    VkCommandPool pool{};
    VkCommandBuffer cmd{};
    VkFence fence{};
    VkBuffer buffer{};
    VkDeviceMemory memory{};
    uint8_t *mapped = nullptr;
    explicit Transfer(Device &device) : d(device) {}
    Transfer(const Transfer &) = delete;
    Transfer &operator=(const Transfer &) = delete;
    ~Transfer() { destroy(); }
    void destroy() {
        if (pending)
            d.WaitForFences(d.handle, 1, &fence, VK_TRUE, UINT64_MAX);
        if (mapped)
            d.UnmapMemory(d.handle, memory);
        if (buffer)
            d.DestroyBuffer(d.handle, buffer, nullptr);
        if (memory)
            d.FreeMemory(d.handle, memory, nullptr);
        if (fence)
            d.DestroyFence(d.handle, fence, nullptr);
        if (pool)
            d.DestroyCommandPool(d.handle, pool, nullptr);
        family = UINT32_MAX;
        capacity = 0;
        pending = false;
        pool = {};
        cmd = {};
        fence = {};
        buffer = {};
        memory = {};
        mapped = nullptr;
    }
    void check(VkResult r) {
        if (r != VK_SUCCESS)
            throw VulkanError(r);
    }
    // Prefer cached memory for buffers the CPU reads back; others are very slow to read.
    void init(uint32_t queue_family, size_t bytes,
              VkMemoryPropertyFlags preferred = VK_MEMORY_PROPERTY_HOST_CACHED_BIT) {
        if (family == queue_family && bytes <= capacity)
            return;
        destroy();
        VkCommandPoolCreateInfo pi{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
        pi.queueFamilyIndex = queue_family;
        check(d.CreateCommandPool(d.handle, &pi, nullptr, &pool));
        VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
        ai.commandPool = pool;
        ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        ai.commandBufferCount = 1;
        check(d.AllocateCommandBuffers(d.handle, &ai, &cmd));
        if (d.loader_data)
            check(d.loader_data(d.handle, cmd));
        VkFenceCreateInfo fi{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        check(d.CreateFence(d.handle, &fi, nullptr, &fence));
        VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
        bi.size = bytes;
        bi.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT |
                   VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        check(d.CreateBuffer(d.handle, &bi, nullptr, &buffer));
        VkMemoryRequirements req;
        d.GetBufferMemoryRequirements(d.handle, buffer, &req);
        allocate(req, preferred);
        check(d.BindBufferMemory(d.handle, buffer, memory, 0));
        void *ptr = nullptr;
        check(d.MapMemory(d.handle, memory, 0, VK_WHOLE_SIZE, 0, &ptr));
        mapped = static_cast<uint8_t *>(ptr);
        family = queue_family;
        capacity = bytes;
    }
    void allocate(const VkMemoryRequirements &req, VkMemoryPropertyFlags preferred) {
        constexpr VkMemoryPropertyFlags required =
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        auto result = VK_ERROR_FEATURE_NOT_PRESENT;
        for (auto flags : {required | preferred, required})
            for (uint32_t i = 0; i < d.memory.memoryTypeCount; ++i) {
                const auto &type = d.memory.memoryTypes[i];
                if (!(req.memoryTypeBits & (1u << i)) || (type.propertyFlags & flags) != flags)
                    continue;
                // Without resizable BAR only 256 MiB of video memory is visible to the
                // CPU. Leave that to the game, which needs it more.
                if ((flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) &&
                    d.memory.memoryHeaps[type.heapIndex].size <= 256u << 20)
                    continue;
                VkMemoryAllocateInfo mi{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
                mi.allocationSize = req.size;
                mi.memoryTypeIndex = i;
                result = d.AllocateMemory(d.handle, &mi, nullptr, &memory);
                if (result == VK_SUCCESS)
                    return;
                memory = {};
                break;
            }
        if (result == VK_ERROR_FEATURE_NOT_PRESENT)
            throw std::runtime_error("no coherent host memory");
        throw VulkanError(result);
    }
    void begin() {
        wait();
        check(d.ResetCommandPool(d.handle, pool, 0));
        VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
        check(d.BeginCommandBuffer(cmd, &bi));
    }
    void barrier(VkImage image, VkImageLayout old, VkImageLayout next) {
        VkImageMemoryBarrier b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
        b.oldLayout = old;
        b.newLayout = next;
        b.srcAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
        b.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
        b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        b.image = image;
        b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        d.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                             VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, nullptr, 0, nullptr, 1, &b);
    }
    // Make a finished copy into the buffer readable by the CPU.
    void host_barrier() {
        VkMemoryBarrier b{VK_STRUCTURE_TYPE_MEMORY_BARRIER};
        b.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
        b.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
        d.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1,
                             &b, 0, nullptr, 0, nullptr);
    }
    void submit(VkQueue queue, uint32_t count, const VkSemaphore *waits,
                VkSemaphore signal = VK_NULL_HANDLE, bool *consumed = nullptr) {
        check(d.EndCommandBuffer(cmd));
        check(d.ResetFences(d.handle, 1, &fence));
        std::vector<VkPipelineStageFlags> stages(count, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
        VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
        si.waitSemaphoreCount = count;
        si.pWaitSemaphores = waits;
        si.pWaitDstStageMask = stages.data();
        si.commandBufferCount = 1;
        si.pCommandBuffers = &cmd;
        if (signal) {
            si.signalSemaphoreCount = 1;
            si.pSignalSemaphores = &signal;
        }
        check(d.QueueSubmit(queue, 1, &si, fence));
        pending = true;
        if (consumed)
            *consumed = true;
    }
    bool done() {
        if (pending) {
            auto r = d.GetFenceStatus(d.handle, fence);
            if (r == VK_NOT_READY)
                return false;
            check(r);
            pending = false;
        }
        return true;
    }
    void wait() {
        if (pending)
            check(d.WaitForFences(d.handle, 1, &fence, VK_TRUE, UINT64_MAX));
        pending = false;
    }
};
struct Hud {
    uint32_t x = 0, y = 0, w = 0, h = 0, frame_w = 0, frame_h = 0;
    uint64_t version = 0; // Changes whenever the pixels do.
    std::vector<uint8_t> pixels;
};
// What it takes to draw the HUD on one swapchain image. By the time the game has
// reacquired that image, the previous use has finished and can be overwritten.
struct Composite {
    Transfer t;
    VkDescriptorPool pool{};
    VkDescriptorSet set{};
    uint64_t version = UINT64_MAX; // HUD already in the buffer.
    explicit Composite(Device &device) : t(device) {}
    ~Composite() { destroy(); }
    void destroy() {
        t.destroy();
        if (pool)
            t.d.DestroyDescriptorPool(t.d.handle, pool, nullptr);
        pool = {};
        set = {};
        version = UINT64_MAX;
    }
    void init(uint32_t family, size_t bytes) {
        if (set && t.family == family && bytes <= t.capacity)
            return;
        destroy();
        // The GPU reads and writes this every frame, and the CPU only fills it once.
        t.init(family, bytes, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
        auto &d = t.d;
        VkDescriptorPoolSize size{VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1};
        VkDescriptorPoolCreateInfo pi{VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
        pi.maxSets = 1;
        pi.poolSizeCount = 1;
        pi.pPoolSizes = &size;
        t.check(d.CreateDescriptorPool(d.handle, &pi, nullptr, &pool));
        VkDescriptorSetAllocateInfo ai{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
        ai.descriptorPool = pool;
        ai.descriptorSetCount = 1;
        ai.pSetLayouts = &d.descriptor_layout;
        t.check(d.AllocateDescriptorSets(d.handle, &ai, &set));
        VkDescriptorBufferInfo buffer{t.buffer, 0, VK_WHOLE_SIZE};
        VkWriteDescriptorSet write{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        write.dstSet = set;
        write.dstBinding = 0;
        write.descriptorCount = 1;
        write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
        write.pBufferInfo = &buffer;
        d.UpdateDescriptorSets(d.handle, 1, &write, 0, nullptr);
    }
};
// Packed regions keep their physical frame coordinates. Preserve the exact
// source pixels, including a small rounding margin at fractional UI scales.
struct CaptureRegion {
    uint32_t x, y, w, h;
};
// Pixels on their way back from the GPU, handed to the CLI by a later present.
struct Readback {
    Transfer t;
    bool pending = false;
    const char *output = ""; // File name without the process ID.
    uint32_t step = 1;       // Only every nth pixel in both directions is kept.
    uint64_t request = 0;
    size_t bytes = 0;
    std::vector<CaptureRegion> regions;
    std::chrono::steady_clock::time_point start{};
    explicit Readback(Device &device) : t(device) {}
};
struct Queue {
    std::shared_ptr<Device> device;
    uint32_t family;
    bool protected_queue = false;
};
struct Swapchain {
    std::shared_ptr<Device> device;
    VkSwapchainKHR handle{};
    VkExtent2D extent{};
    VkFormat format{};
    VkColorSpaceKHR space{}; // Resolved pixel encoding; presentation may use PASS_THROUGH.
    std::vector<VkImage> images;
    std::vector<VkSemaphore> ready;
    uint64_t last_capture = 0;
    std::chrono::steady_clock::time_point next_choice{}, choice_deadline{}, next_title{};
    bool watched = false; // The CLI wants to know the title of the current screen.
    bool enabled = false;
    bool wayland = false;
    Hud hud;
    struct stat hud_file {}; // Identifies the file that hud was read from.
    std::map<VkImage, std::unique_ptr<Composite>> composites;
    std::unique_ptr<Readback> readback;
    // Must run while the device exists, so the destructor is too late.
    void release() {
        composites.clear();
        readback.reset();
        for (auto semaphore : ready)
            if (semaphore)
                device->DestroySemaphore(device->handle, semaphore, nullptr);
        ready.clear();
    }
};
std::mutex mutex;
std::map<void *, std::shared_ptr<Instance>> instances;
std::map<VkDevice, std::shared_ptr<Device>> devices;
std::map<VkQueue, Queue> queues;
// Never destroyed: if the game exits without cleaning up, the driver may already be
// gone when static destructors would release these resources.
auto &swaps = *new std::map<VkSwapchainKHR, std::shared_ptr<Swapchain>>;
std::map<VkSurfaceKHR, bool> wayland_surfaces;
void *dispatch_key(void *h) { return *reinterpret_cast<void **>(h); }
std::string session() {
    const char *s = getenv("WFFP_SESSION");
    return s ? s : "";
}
std::string file(const std::string &name) { return session() + "/" + name; }
std::string pidfile(const std::string &name) { return file(name + "-" + std::to_string(getpid())); }
void log(const char *s) {
    std::fprintf(stderr, "wffp-hud: %s\n", s);
    if (const char *path = getenv("WFFP_LOG_FILE"); path && *path)
        if (auto *out = std::fopen(path, "a")) {
            std::fprintf(out, "wffp-hud: %s\n", s);
            std::fclose(out);
        }
}
// Use a separate XCB connection so the timeout can restore the cursor without
// touching the game's Xlib connection or requiring XInitThreads in the game.
class X11CaptureCursor {
    xcb_connection_t *connection = nullptr;
    xcb_window_t root = XCB_NONE;
    bool initialized = false;

  public:
    ~X11CaptureCursor() {
        if (connection)
            xcb_disconnect(connection);
    }
    bool hide() {
        if (!initialized) {
            initialized = true;
            const char *display = getenv("DISPLAY");
            if (!display || !*display)
                return false;
            int screen = 0;
            connection = xcb_connect(display, &screen);
            if (xcb_connection_has_error(connection)) {
                log("cursor hiding unavailable: cannot connect to the game's X11 display");
                return false;
            }
            const auto *extension = xcb_get_extension_data(connection, &xcb_xfixes_id);
            if (!extension || !extension->present)
                return false;
            auto cookie = xcb_xfixes_query_version(connection, 4, 0);
            auto *version = xcb_xfixes_query_version_reply(connection, cookie, nullptr);
            bool supported = version && version->major_version >= 4;
            std::free(version);
            if (!supported)
                return false;
            auto screens = xcb_setup_roots_iterator(xcb_get_setup(connection));
            for (int i = 0; i < screen && screens.rem; ++i)
                xcb_screen_next(&screens);
            if (!screens.rem)
                return false;
            root = screens.data->root;
        }
        if (!connection || root == XCB_NONE || xcb_connection_has_error(connection))
            return false;
        auto *error = xcb_request_check(connection, xcb_xfixes_hide_cursor_checked(connection, root));
        bool success = !error && !xcb_connection_has_error(connection);
        std::free(error);
        if (success && getenv("WFFP_TIMINGS"))
            log("Cursor hidden for capture");
        return success;
    }
    void show() {
        xcb_xfixes_show_cursor(connection, root);
        xcb_flush(connection);
        if (getenv("WFFP_TIMINGS"))
            log("Cursor restored after capture or timeout");
    }
};
X11CaptureCursor x11_capture_cursor;
CaptureCursor capture_cursor([] { return x11_capture_cursor.hide(); },
                             [] { x11_capture_cursor.show(); });
uint64_t read_counter(const std::string &path) {
    uint64_t n = 0;
    std::ifstream(path) >> n;
    return n;
}
void atomic_write(const std::string &path, const void *bytes, size_t size) {
    auto temp = path + ".tmp-" + std::to_string(getpid());
    {
        std::ofstream out(temp, std::ios::binary | std::ios::trunc);
        out.write(static_cast<const char *>(bytes), size);
        if (!out)
            return;
    }
    std::rename(temp.c_str(), path.c_str());
}
void counter(const std::string &path, uint64_t value) {
    auto s = std::to_string(value);
    atomic_write(path, s.data(), s.size());
}
// Fixed little-endian wire format, independent of the game's pointer width.
uint32_t le32(const uint8_t *p) {
    return p[0] | uint32_t(p[1]) << 8 | uint32_t(p[2]) << 16 | uint32_t(p[3]) << 24;
}
void put32(std::vector<uint8_t> &v, uint32_t n) {
    for (int i = 0; i < 4; ++i)
        v.push_back(n >> (8 * i));
}
Hud read_hud(VkExtent2D extent) {
    Hud hud;
    std::ifstream in(pidfile("hud"), std::ios::binary);
    uint8_t header[28];
    if (!in.read(reinterpret_cast<char *>(header), 28) || std::memcmp(header, "WFH1", 4))
        return hud;
    hud.x = le32(header + 4);
    hud.y = le32(header + 8);
    hud.w = le32(header + 12);
    hud.h = le32(header + 16);
    hud.frame_w = le32(header + 20);
    hud.frame_h = le32(header + 24);
    if (!hud.w || !hud.h || hud.frame_w != extent.width || hud.frame_h != extent.height ||
        hud.x >= extent.width || hud.y >= extent.height || hud.w > extent.width - hud.x ||
        hud.h > extent.height - hud.y || uint64_t(hud.w) * hud.h > 4194304)
        return Hud{};
    hud.pixels.resize(size_t(hud.w) * hud.h * 4);
    if (!in.read(reinterpret_cast<char *>(hud.pixels.data()), hud.pixels.size()))
        return Hud{};
    return hud;
}
// The CLI replaces the whole file to change the HUD and removes it to hide it, so
// the pixels only need to be read again when it is a different file.
void update_hud(Swapchain &s) {
    static uint64_t version = 0;
    struct stat file {};
    if (stat(pidfile("hud").c_str(), &file)) {
        if (s.hud_file.st_ino)
            s.hud = {};
        s.hud_file = {};
        return;
    }
    auto same_time = [](const timespec &a, const timespec &b) {
        return a.tv_sec == b.tv_sec && a.tv_nsec == b.tv_nsec;
    };
    if (file.st_ino == s.hud_file.st_ino && file.st_dev == s.hud_file.st_dev &&
        file.st_size == s.hud_file.st_size && same_time(file.st_mtim, s.hud_file.st_mtim) &&
        same_time(file.st_ctim, s.hud_file.st_ctim))
        return;
    s.hud = read_hud(s.extent);
    s.hud.version = ++version;
    s.hud_file = file;
}
// Physical pixels per pixel of the game's UI at 1080p.
float ui_scale(const Swapchain &s) {
    float ui = 1.f;
    if (const char *value = getenv("WFFP_GAME_UI_SCALE")) {
        float parsed = std::strtof(value, nullptr);
        if (std::isfinite(parsed) && parsed > 0 && parsed <= 3)
            ui = parsed;
    }
    return s.extent.height / 1080.f * ui;
}
// The title's large letters stay readable at half the 1080p size. Skipping the other
// pixels keeps checking it regularly as cheap as sampling the selection.
uint32_t title_step(const Swapchain &s) { return std::max(1u, uint32_t(ui_scale(s) * 2.f)); }
std::vector<CaptureRegion> capture_regions(const Swapchain &s, uint64_t request,
                                           unsigned choice_slots = 0, bool title = false) {
    // Match the physical UI geometry in lib/src/util.rs and lib/src/ocr.rs.
    float scale = ui_scale(s);
    std::vector<CaptureRegion> regions;
    auto add = [&](float x, float y, float w, float h) {
        auto left = uint32_t(std::clamp(std::floor(x) - 2.f, 0.f, float(s.extent.width)));
        auto top = uint32_t(std::clamp(std::floor(y) - 2.f, 0.f, float(s.extent.height)));
        auto right = uint32_t(std::clamp(std::ceil(x + w) + 2.f, 0.f, float(s.extent.width)));
        auto bottom = uint32_t(std::clamp(std::ceil(y + h) + 2.f, 0.f, float(s.extent.height)));
        if (right > left && bottom > top)
            regions.push_back({left, top, right - left, bottom - top});
    };
    if (title) {
        add(187.5f * scale, 45.f * scale, 675.f * scale, 45.f * scale);
        return regions;
    }
    if (choice_slots == 3 || choice_slots == 4) {
        // Only the small upper-right selection markers, centered like the OCR slots.
        for (unsigned i = 0; i < choice_slots; ++i) {
            float right = s.extent.width / 2.f + (i + 1.f - choice_slots / 2.f) * 240.f * scale;
            add(right - 36.f * scale, 220.f * scale, 36.f * scale, 36.f * scale);
        }
        return regions;
    }
    bool theme_test = read_counter(file("test-capture")) == request;
    // The theme test samples the title's actual letter strokes. Rewards still
    // need the separate primary reference when the menu title is absent.
    if (!theme_test)
        add(std::floor(105.f * scale) - 1.f, std::floor(85.f * scale), 3.f, 3.f);
    add(187.5f * scale, 45.f * scale, 675.f * scale, 45.f * scale);
    if (!theme_test)
        add(s.extent.width / 2.f - 960.f * scale / 2.f,
            220.f * scale + 240.f * scale - 48.f * scale, 960.f * scale, 48.f * scale);
    return regions;
}
float hdr_white() {
    if (const char *e = getenv("WFFP_HDR_WHITE")) {
        float f = std::strtof(e, nullptr);
        if (std::isfinite(f) && f >= 80 && f <= 1000)
            return f;
    }
    return 203.f;
}
void write_frame(Swapchain &s, const uint8_t *data, const std::vector<CaptureRegion> &regions,
                 uint64_t request, float white, const char *output = "frame", uint32_t step = 1) {
    std::vector<uint8_t> out;
    size_t pixels = 0;
    for (const auto &r : regions)
        pixels += size_t(r.w) * r.h;
    out.reserve(24 + regions.size() * 16 + pixels * 4);
    for (char c : std::string("WFF2"))
        out.push_back(c);
    put32(out, s.extent.width / step);
    put32(out, s.extent.height / step);
    put32(out, uint32_t(request));
    put32(out, uint32_t(request >> 32));
    put32(out, uint32_t(regions.size()));
    size_t offset = 0;
    unsigned stride = pixel_size(s.format);
    for (const auto &r : regions) {
        uint32_t w = r.w / step, h = r.h / step;
        for (uint32_t value : {r.x / step, r.y / step, w, h})
            put32(out, value);
        size_t start = out.size();
        out.resize(start + size_t(w) * h * 4);
        if (step == 1)
            to_sdr(data + offset, out.data() + start, size_t(w) * h, s.format, s.space, white);
        else
            for (size_t i = 0; i < size_t(w) * h; ++i)
                to_sdr(data + offset + (i / w * r.w + i % w) * step * stride,
                       out.data() + start + i * 4, 1, s.format, s.space, white);
        offset += size_t(r.w) * r.h * stride;
    }
    atomic_write(pidfile(output), out.data(), out.size());
}
// XQueryKeymap observes keys without grabs or windows, including Proton's Xwayland window.
// Native Wayland uses the CLI's portal shortcut instead.
class Keyboard {
    Display *display = nullptr;
    struct Binding {
        KeyCode key = 0;
        unsigned modifiers = 0;
        bool down = false;
        std::string counter_name;
    } toggle{0, 0, false, "toggle"}, test_toggle{0, 0, false, "test-toggle"};
    std::chrono::steady_clock::time_point last{};

    void initialize(Binding &binding, const char *env, const char *fallback) {
        std::string trigger = getenv(env) ? getenv(env) : fallback;
        size_t pos;
        while ((pos = trigger.find('+')) != std::string::npos) {
            auto mod = trigger.substr(0, pos);
            trigger.erase(0, pos + 1);
            if (mod == "Ctrl" || mod == "Control" || mod == "ctrl" || mod == "control")
                binding.modifiers |= ControlMask;
            else if (mod == "Shift" || mod == "shift")
                binding.modifiers |= ShiftMask;
            else if (mod == "Alt" || mod == "alt")
                binding.modifiers |= Mod1Mask;
            else if (mod == "Super" || mod == "super" || mod == "Meta" || mod == "meta")
                binding.modifiers |= Mod4Mask;
            else {
                log("unknown shortcut modifier");
                return;
            }
        }
        binding.key = XKeysymToKeycode(display, XStringToKeysym(trigger.c_str()));
        if (!binding.key)
            log("unknown shortcut key; use an X11 keysym such as Home or F6");
    }

    void poll_binding(Binding &binding, const char *keys, unsigned mask) {
        if (!binding.key)
            return;
        bool pressed = (keys[binding.key / 8] & (1 << (binding.key % 8))) &&
                       (mask & (ShiftMask | ControlMask | Mod1Mask | Mod4Mask)) == binding.modifiers;
        if (pressed && !binding.down) {
            auto path = pidfile(binding.counter_name);
            counter(path, read_counter(path) + 1);
        }
        binding.down = pressed;
    }

  public:
    ~Keyboard() {
        if (display)
            XCloseDisplay(display);
    }
    void poll() {
        if (const char *method = getenv("WFFP_GAME_SHORTCUT");
            method && std::string(method) != "x11")
            return;
        auto now = std::chrono::steady_clock::now();
        if (now - last < std::chrono::milliseconds(16))
            return;
        last = now;
        static bool initialized = false;
        if (!initialized) {
            initialized = true;
            if (!getenv("DISPLAY"))
                return;
            display = XOpenDisplay(nullptr);
            if (!display) {
                log("X11 shortcut unavailable; use --game-shortcut portal");
                return;
            }
            initialize(toggle, "WFFP_HOTKEY", "Home");
            initialize(test_toggle, "WFFP_TEST_HOTKEY", "F8");
        }
        if (!display)
            return;
        char keys[32];
        XQueryKeymap(display, keys);
        unsigned mask = 0;
        Window root, child;
        int rx, ry, wx, wy;
        XQueryPointer(display, DefaultRootWindow(display), &root, &child, &rx, &ry, &wx, &wy,
                      &mask);
        poll_binding(toggle, keys, mask);
        poll_binding(test_toggle, keys, mask);
    }
};
Keyboard keyboard;
// Compose on a storage buffer so swapchains need only transfer usage, not
// storage-image support or extra game features. No host readback while visible.
void gpu_composite(Swapchain &s, VkImage image, const Queue &q, VkQueue queue, uint32_t wait_count,
                   const VkSemaphore *waits, VkSemaphore signal, const Hud &hud, float white,
                   VkImageLayout layout, bool *consumed) {
    auto &d = *q.device;
    d.create_compositor();
    size_t count = size_t(hud.w) * hud.h, game_bytes = count * pixel_size(s.format);
    auto &slot = s.composites[image];
    if (!slot)
        slot = std::make_unique<Composite>(d);
    slot->init(q.family, game_bytes + count * 4);
    auto &t = slot->t;
    t.begin();
    if (slot->version != hud.version) {
        std::memcpy(t.mapped + game_bytes, hud.pixels.data(), count * 4);
        slot->version = hud.version;
    }
    t.barrier(image, layout, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    VkBufferImageCopy region{};
    region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    region.imageOffset = {int32_t(hud.x), int32_t(hud.y), 0};
    region.imageExtent = {hud.w, hud.h, 1};
    d.CmdCopyImageToBuffer(t.cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, t.buffer, 1,
                           &region);
    VkBufferMemoryBarrier barrier{VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER};
    barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT | VK_ACCESS_HOST_WRITE_BIT;
    barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT;
    barrier.srcQueueFamilyIndex = barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    barrier.buffer = t.buffer;
    barrier.size = VK_WHOLE_SIZE;
    d.CmdPipelineBarrier(t.cmd, VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_HOST_BIT,
                         VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, nullptr, 1, &barrier, 0,
                         nullptr);
    uint32_t format =
        s.format == VK_FORMAT_R16G16B16A16_SFLOAT                                       ? 4
        : s.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32                                ? 2
        : s.format == VK_FORMAT_A2R10G10B10_UNORM_PACK32                                ? 3
        : (s.format == VK_FORMAT_B8G8R8A8_UNORM || s.format == VK_FORMAT_B8G8R8A8_SRGB) ? 1
                                                                                        : 0;
    uint32_t space = s.space == VK_COLOR_SPACE_HDR10_ST2084_EXT           ? 1
                     : s.space == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT ? 2
                                                                          : 0;
    struct Params {
        uint32_t format, space, count, hud_offset;
        float white;
    } params{format, space, uint32_t(count), uint32_t(game_bytes / 4), white};
    d.CmdBindPipeline(t.cmd, VK_PIPELINE_BIND_POINT_COMPUTE, d.pipeline);
    d.CmdBindDescriptorSets(t.cmd, VK_PIPELINE_BIND_POINT_COMPUTE, d.pipeline_layout, 0, 1,
                            &slot->set, 0, nullptr);
    d.CmdPushConstants(t.cmd, d.pipeline_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(params),
                       &params);
    d.CmdDispatch(t.cmd, 256, (count + 16383) / 16384, 1);
    barrier.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
    barrier.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    d.CmdPipelineBarrier(t.cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                         VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, nullptr, 1, &barrier, 0, nullptr);
    t.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    d.CmdCopyBufferToImage(t.cmd, t.buffer, image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1,
                           &region);
    t.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, layout);
    t.submit(queue, wait_count, waits, signal, consumed);
}
// Hand over a capture once the GPU has finished it, normally at the next present.
void collect_readback(Swapchain &s, bool wait = false) {
    if (!s.readback || !s.readback->pending)
        return;
    auto &r = *s.readback;
    if (wait)
        r.t.wait();
    else if (!r.t.done())
        return;
    r.pending = false;
    auto ready = std::chrono::steady_clock::now();
    write_frame(s, r.t.mapped, r.regions, r.request, hdr_white(), r.output, r.step);
    // Titles are sampled all the time and would bury everything else in the log.
    if (getenv("WFFP_TIMINGS") && std::strcmp(r.output, "title")) {
        auto ms = [](auto duration) {
            return std::chrono::duration<double, std::milli>(duration).count();
        };
        char message[256];
        std::snprintf(message, sizeof(message),
                      "Capture timing: request=%llu, GPU readback %.2f ms, convert/write %.2f ms, %zu bytes from %zu regions",
                      static_cast<unsigned long long>(r.request), ms(ready - r.start),
                      ms(std::chrono::steady_clock::now() - ready), r.bytes, r.regions.size());
        log(message);
    }
}
// Without a HUD, give back the memory as the game cycles through its images.
void release_unused(Swapchain &s, VkImage image) {
    s.composites.erase(image);
    if (!s.watched && s.readback && !s.readback->pending)
        s.readback.reset();
}
// Used by the swapchain hook and the windowless integration tests. Capture always precedes HUD
// composition.
void process(Swapchain &s, VkImage image, const Queue &q, VkQueue queue, uint32_t wait_count,
             const VkSemaphore *waits, VkSemaphore signal, const Hud &hud, bool capture,
             uint64_t request, VkImageLayout layout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
             bool *consumed = nullptr, unsigned choice_slots = 0, bool title = false) {
    bool visible = !hud.pixels.empty();
    float white = hdr_white();
    bool compute = q.device->families[q.family].queueFlags & VK_QUEUE_COMPUTE_BIT;
    if (capture) {
        // Captures are far apart, so this waits only if the last one is still in flight.
        collect_readback(s, true);
        auto regions = capture_regions(s, request, choice_slots, title);
        std::vector<VkBufferImageCopy> copies;
        size_t bytes = 0;
        for (const auto &r : regions) {
            VkBufferImageCopy copy{};
            copy.bufferOffset = bytes;
            copy.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
            copy.imageOffset = {int32_t(r.x), int32_t(r.y), 0};
            copy.imageExtent = {r.w, r.h, 1};
            copies.push_back(copy);
            bytes += size_t(r.w) * r.h * pixel_size(s.format);
        }
        if (copies.empty())
            throw std::runtime_error("no valid OCR capture regions");
        if (!s.readback)
            s.readback = std::make_unique<Readback>(*q.device);
        auto &r = *s.readback;
        r.t.init(q.family, bytes);
        r.t.begin();
        r.t.barrier(image, layout, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
        q.device->CmdCopyImageToBuffer(r.t.cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                                       r.t.buffer, uint32_t(copies.size()), copies.data());
        r.t.host_barrier();
        r.t.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, layout);
        r.t.submit(queue, wait_count, waits, visible ? VK_NULL_HANDLE : signal, consumed);
        r.start = std::chrono::steady_clock::now();
        r.regions = std::move(regions);
        r.request = request;
        r.bytes = bytes;
        r.output = title ? "title" : choice_slots ? "choice" : "frame";
        r.step = title ? title_step(s) : 1;
        r.pending = true;
        // Capture excludes any visible HUD: the queue runs that copy before composing
        // the HUD in its own small rectangle on either the GPU or CPU fallback.
        if (visible)
            process(s, image, q, queue, 0, nullptr, signal, hud, false, request, layout,
                    consumed);
        return;
    }
    if (visible && compute) {
        gpu_composite(s, image, q, queue, wait_count, waits, signal, hud, white, layout, consumed);
        return;
    }
    // Rare queues without compute support: blending on the CPU has to wait for the pixels.
    uint32_t x = hud.x, y = hud.y, w = hud.w, h = hud.h;
    unsigned stride = pixel_size(s.format);
    Transfer t(*q.device);
    t.init(q.family, size_t(w) * h * stride);
    t.begin();
    t.barrier(image, layout, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    VkBufferImageCopy region{};
    region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    region.imageOffset = {int32_t(x), int32_t(y), 0};
    region.imageExtent = {w, h, 1};
    q.device->CmdCopyImageToBuffer(t.cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, t.buffer, 1,
                                   &region);
    t.host_barrier();
    t.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, layout);
    t.submit(queue, wait_count, waits, visible ? VK_NULL_HANDLE : signal, consumed);
    t.wait();
    if (visible) {
        // Copy only the HUD rectangle back. Pixels outside it are never round-tripped.
        for (uint32_t row = 0; row < hud.h; ++row) {
            auto *dst = t.mapped + (size_t(hud.y - y + row) * w + hud.x - x) * stride;
            blend(dst, hud.pixels.data() + size_t(row) * hud.w * 4, hud.w, s.format, s.space,
                  white);
        }
        t.begin();
        t.barrier(image, layout, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
        region.bufferOffset = (size_t(hud.y - y) * w + hud.x - x) * stride;
        region.bufferRowLength = w;
        region.imageOffset = {int32_t(hud.x), int32_t(hud.y), 0};
        region.imageExtent = {hud.w, hud.h, 1};
        q.device->CmdCopyBufferToImage(t.cmd, t.buffer, image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                                       1, &region);
        t.barrier(image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, layout);
        t.submit(queue, 0, nullptr, signal);
    }
}
} // namespace wffp

extern "C" {
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL wffpGetInstanceProcAddr(VkInstance, const char *);
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL wffpGetDeviceProcAddr(VkDevice, const char *);
VKAPI_ATTR VkResult VKAPI_CALL wffpCreateInstance(const VkInstanceCreateInfo *ci,
                                                  const VkAllocationCallbacks *a, VkInstance *out) {
    auto *link = reinterpret_cast<VkLayerInstanceCreateInfo *>(const_cast<void *>(ci->pNext));
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO &&
                     link->function == VK_LAYER_LINK_INFO))
        link = reinterpret_cast<VkLayerInstanceCreateInfo *>(const_cast<void *>(link->pNext));
    if (!link)
        return VK_ERROR_INITIALIZATION_FAILED;
    auto gipa = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    auto create = reinterpret_cast<PFN_vkCreateInstance>(gipa(nullptr, "vkCreateInstance"));
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    auto result = create(ci, a, out);
    if (result != VK_SUCCESS)
        return result;
    auto i = std::make_shared<wffp::Instance>();
    i->handle = *out;
    i->gipa = gipa;
    i->memory = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(
        gipa(*out, "vkGetPhysicalDeviceMemoryProperties"));
    i->queues = reinterpret_cast<PFN_vkGetPhysicalDeviceQueueFamilyProperties>(
        gipa(*out, "vkGetPhysicalDeviceQueueFamilyProperties"));
    i->caps = reinterpret_cast<PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR>(
        gipa(*out, "vkGetPhysicalDeviceSurfaceCapabilitiesKHR"));
    std::lock_guard guard(wffp::mutex);
    wffp::instances[wffp::dispatch_key(*out)] = i;
    return result;
}
VKAPI_ATTR void VKAPI_CALL wffpDestroyInstance(VkInstance instance,
                                               const VkAllocationCallbacks *a) {
    std::shared_ptr<wffp::Instance> i;
    {
        std::lock_guard guard(wffp::mutex);
        auto it = wffp::instances.find(wffp::dispatch_key(instance));
        if (it == wffp::instances.end())
            return;
        i = it->second;
        wffp::instances.erase(it);
    }
    reinterpret_cast<PFN_vkDestroyInstance>(i->gipa(instance, "vkDestroyInstance"))(instance, a);
}
VKAPI_ATTR VkResult VKAPI_CALL wffpCreateDevice(VkPhysicalDevice physical,
                                                const VkDeviceCreateInfo *ci,
                                                const VkAllocationCallbacks *a, VkDevice *out) {
    auto *link = reinterpret_cast<VkLayerDeviceCreateInfo *>(const_cast<void *>(ci->pNext));
    PFN_vkSetDeviceLoaderData loader = nullptr;
    for (auto *p = link; p;
         p = reinterpret_cast<VkLayerDeviceCreateInfo *>(const_cast<void *>(p->pNext)))
        if (p->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO &&
            p->function == VK_LOADER_DATA_CALLBACK)
            loader = p->u.pfnSetDeviceLoaderData;
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO &&
                     link->function == VK_LAYER_LINK_INFO))
        link = reinterpret_cast<VkLayerDeviceCreateInfo *>(const_cast<void *>(link->pNext));
    if (!link)
        return VK_ERROR_INITIALIZATION_FAILED;
    std::shared_ptr<wffp::Instance> i;
    {
        std::lock_guard guard(wffp::mutex);
        i = wffp::instances.at(wffp::dispatch_key(physical));
    }
    auto create = reinterpret_cast<PFN_vkCreateDevice>(
        link->u.pLayerInfo->pfnNextGetInstanceProcAddr(i->handle, "vkCreateDevice"));
    auto gdpa = link->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    auto result = create(physical, ci, a, out);
    if (result != VK_SUCCESS)
        return result;
    auto d = std::make_shared<wffp::Device>();
    d->handle = *out;
    d->physical = physical;
    d->instance = i;
    d->gdpa = gdpa;
    d->loader_data = loader;
    d->load();
    i->memory(physical, &d->memory);
    uint32_t n = 0;
    i->queues(physical, &n, nullptr);
    d->families.resize(n);
    i->queues(physical, &n, d->families.data());
    std::lock_guard guard(wffp::mutex);
    wffp::devices[*out] = d;
    return result;
}
VKAPI_ATTR void VKAPI_CALL wffpDestroyDevice(VkDevice device, const VkAllocationCallbacks *a) {
    std::shared_ptr<wffp::Device> d;
    {
        std::lock_guard guard(wffp::mutex);
        d = wffp::devices.at(device);
        wffp::devices.erase(device);
        for (auto it = wffp::queues.begin(); it != wffp::queues.end();)
            if (it->second.device == d)
                it = wffp::queues.erase(it);
            else
                ++it;
        for (auto it = wffp::swaps.begin(); it != wffp::swaps.end();)
            if (it->second->device == d) {
                it->second->release();
                it = wffp::swaps.erase(it);
            } else
                ++it;
    }
    d->destroy_compositor();
    d->DestroyDevice(device, a);
}
VKAPI_ATTR void VKAPI_CALL wffpGetDeviceQueue(VkDevice device, uint32_t family, uint32_t index,
                                              VkQueue *out) {
    std::lock_guard guard(wffp::mutex);
    auto d = wffp::devices.at(device);
    d->GetDeviceQueue(device, family, index, out);
    wffp::queues.insert_or_assign(*out, wffp::Queue{d, family});
}
VKAPI_ATTR void VKAPI_CALL wffpGetDeviceQueue2(VkDevice device, const VkDeviceQueueInfo2 *info,
                                               VkQueue *out) {
    std::lock_guard guard(wffp::mutex);
    auto d = wffp::devices.at(device);
    d->GetDeviceQueue2(device, info, out);
    if (*out)
        wffp::queues.insert_or_assign(
            *out, wffp::Queue{d, info->queueFamilyIndex,
                              bool(info->flags & VK_DEVICE_QUEUE_CREATE_PROTECTED_BIT)});
}
VKAPI_ATTR VkResult VKAPI_CALL wffpCreateWaylandSurfaceKHR(VkInstance instance,
                                                           const VkWaylandSurfaceCreateInfoKHR *ci,
                                                           const VkAllocationCallbacks *a,
                                                           VkSurfaceKHR *out) {
    std::shared_ptr<wffp::Instance> i;
    {
        std::lock_guard guard(wffp::mutex);
        i = wffp::instances.at(wffp::dispatch_key(instance));
    }
    auto create = reinterpret_cast<PFN_vkCreateWaylandSurfaceKHR>(
        i->gipa(instance, "vkCreateWaylandSurfaceKHR"));
    if (!create)
        return VK_ERROR_EXTENSION_NOT_PRESENT;
    auto result = create(instance, ci, a, out);
    if (result == VK_SUCCESS) {
        std::lock_guard guard(wffp::mutex);
        wffp::wayland_surfaces[*out] = true;
    }
    return result;
}
VKAPI_ATTR void VKAPI_CALL wffpDestroySurfaceKHR(VkInstance instance, VkSurfaceKHR surface,
                                                 const VkAllocationCallbacks *a) {
    std::shared_ptr<wffp::Instance> i;
    {
        std::lock_guard guard(wffp::mutex);
        i = wffp::instances.at(wffp::dispatch_key(instance));
        wffp::wayland_surfaces.erase(surface);
    }
    reinterpret_cast<PFN_vkDestroySurfaceKHR>(i->gipa(instance, "vkDestroySurfaceKHR"))(instance,
                                                                                        surface, a);
}
VKAPI_ATTR VkResult VKAPI_CALL wffpCreateSwapchainKHR(VkDevice device,
                                                      const VkSwapchainCreateInfoKHR *info,
                                                      const VkAllocationCallbacks *a,
                                                      VkSwapchainKHR *out) {
    std::shared_ptr<wffp::Device> d;
    bool wayland = false;
    {
        std::lock_guard guard(wffp::mutex);
        d = wffp::devices.at(device);
        wayland = wffp::wayland_surfaces.count(info->surface) > 0;
    }
    auto ci = *info;
    bool wine_wayland = wayland && (getenv("WINEPREFIX") || getenv("STEAM_COMPAT_DATA_PATH"));
    const char *encoding = getenv("WFFP_GAME_COLOR_SPACE");
    auto space = wffp::resolve_space(ci.imageFormat, ci.imageColorSpace, encoding, wine_wayland);
    constexpr VkImageUsageFlags transfer = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    bool enabled = false;
    std::string reason;
    VkSurfaceCapabilitiesKHR caps{};
    VkResult caps_result = VK_NOT_READY;
    if (!wffp::session().empty()) {
        if (!wffp::pixel_size(ci.imageFormat))
            reason = "unsupported pixel format";
        else if (!wffp::supported_space(space))
            reason = ci.imageColorSpace == VK_COLOR_SPACE_PASS_THROUGH_EXT
                ? "unknown pass-through encoding; set --game-color-space hdr10, scrgb, or srgb"
                : "unsupported color space";
        else if (ci.imageArrayLayers != 1)
            reason = "array-layer swapchain is unsupported";
        else if (uint64_t(ci.imageExtent.width) * ci.imageExtent.height > 33177600)
            reason = "swapchain exceeds the capture size limit";
        else if (ci.flags & VK_SWAPCHAIN_CREATE_PROTECTED_BIT_KHR)
            reason = "protected swapchain";
        else if (ci.presentMode == VK_PRESENT_MODE_SHARED_DEMAND_REFRESH_KHR ||
                 ci.presentMode == VK_PRESENT_MODE_SHARED_CONTINUOUS_REFRESH_KHR)
            reason = "shared-present swapchain is unsupported";
        else if ((ci.imageUsage & transfer) == transfer)
            enabled = true;
        else if (!d->instance->caps)
            reason = "surface capability query is unavailable";
        else {
            caps_result = d->instance->caps(d->physical, ci.surface, &caps);
            if (caps_result != VK_SUCCESS)
                reason = "surface capability query failed";
            else if ((caps.supportedUsageFlags & transfer) != transfer)
                reason = "surface lacks transfer-source or transfer-destination usage";
            else {
                ci.imageUsage |= transfer;
                enabled = true;
            }
        }
    }
    auto result = d->CreateSwapchainKHR(device, &ci, a, out);
    if (result != VK_SUCCESS)
        return result;
    auto s = std::make_shared<wffp::Swapchain>();
    s->device = d;
    s->handle = *out;
    s->extent = ci.imageExtent;
    s->format = ci.imageFormat;
    s->space = space;
    s->enabled = enabled;
    s->wayland = wayland;
    if (enabled) {
        uint32_t n = 0;
        result = d->GetSwapchainImagesKHR(device, *out, &n, nullptr);
        if (result == VK_SUCCESS) {
            s->images.resize(n);
            result = d->GetSwapchainImagesKHR(device, *out, &n, s->images.data());
        }
        s->enabled = result == VK_SUCCESS && n > 0;
        if (!s->enabled)
            reason = "swapchain image enumeration failed (VkResult=" + std::to_string(result) + ")";
        s->ready.resize(n);
        VkSemaphoreCreateInfo sem{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        for (auto &v : s->ready) {
            auto sem_result = d->CreateSemaphore(device, &sem, nullptr, &v);
            if (sem_result != VK_SUCCESS) {
                s->enabled = false;
                reason = "present semaphore allocation failed (VkResult=" + std::to_string(sem_result) + ")";
            }
        }
        if (s->enabled) {
            if (s->wayland)
                wffp::counter(wffp::pidfile("wayland"), 1);
            wffp::counter(wffp::pidfile("layer"), uint64_t(s->extent.width) * s->extent.height);
            // Resizing recreates swapchains; announce attachment only once per process.
            static std::once_flag attached;
            std::call_once(attached, [&] {
                std::string message = "Vulkan swapchain attached";
                if (ci.imageColorSpace == VK_COLOR_SPACE_PASS_THROUGH_EXT) {
                    const char *name = space == VK_COLOR_SPACE_HDR10_ST2084_EXT ? "HDR10/PQ" :
                        space == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT ? "scRGB" : "sRGB";
                    message += std::string(" (pass-through decoded as ") + name + ", " +
                        (encoding ? encoding : "auto") + ")";
                }
                wffp::log(message.c_str());
            });
        }
    }
    if (!s->enabled && !reason.empty()) {
        std::ostringstream message;
        message << "overlay disabled: " << reason
                << "; pid=" << getpid() << " format=" << ci.imageFormat << " colorSpace=" << ci.imageColorSpace
                << " layers=" << ci.imageArrayLayers << " presentMode=" << ci.presentMode
                << " flags=0x" << std::hex << ci.flags << " imageUsage=0x" << ci.imageUsage
                << " surfaceUsage=0x" << caps.supportedUsageFlags << std::dec
                << " capsResult=" << (caps_result == VK_NOT_READY ? "not-queried" : std::to_string(caps_result));
        // Suppress duplicate diagnostics during resize, while retaining new failure modes.
        auto key = message.str();
        std::lock_guard guard(wffp::mutex);
        if (d->swapchain_rejections.insert(key).second) {
            message << " extent=" << ci.imageExtent.width << 'x' << ci.imageExtent.height;
            wffp::log(message.str().c_str());
        }
    }
    {
        std::lock_guard guard(wffp::mutex);
        wffp::swaps[*out] = s;
        // Compiling the shader can take 20 ms. Do it while the game is loading, not in the
        // first frame with a HUD, which tries again if this fails.
        if (s->enabled)
            try {
                d->create_compositor();
            } catch (const wffp::VulkanError &) {
            }
    }
    return VK_SUCCESS;
}
VKAPI_ATTR void VKAPI_CALL wffpDestroySwapchainKHR(VkDevice device, VkSwapchainKHR swap,
                                                   const VkAllocationCallbacks *a) {
    std::lock_guard guard(wffp::mutex);
    auto d = wffp::devices.at(device);
    auto it = wffp::swaps.find(swap);
    if (it != wffp::swaps.end()) {
        it->second->release();
        wffp::swaps.erase(it);
    }
    d->DestroySwapchainKHR(device, swap, a);
}
VKAPI_ATTR VkResult VKAPI_CALL wffpQueuePresentKHR(VkQueue queue, const VkPresentInfoKHR *info) {
    // Short, serialized hook; applications already externally synchronize their queue.
    // Only the CPU fallback waits for the GPU here, and presenting, which can block, is
    // unlocked.
    std::unique_lock guard(wffp::mutex);
    auto qi = wffp::queues.find(queue);
    if (qi == wffp::queues.end())
        return VK_ERROR_INITIALIZATION_FAILED;
    auto q = qi->second;
    auto copy = *info;
    if (wffp::session().empty()) {
        wffp::capture_cursor.cancel();
        guard.unlock();
        return q.device->QueuePresentKHR(queue, info);
    }
    std::vector<VkSemaphore> signals;
    uint32_t wait_count = info->waitSemaphoreCount;
    const VkSemaphore *waits = info->pWaitSemaphores;
    uint64_t request = wffp::read_counter(wffp::file("capture"));
    bool pending = false, x11_capture = false;
    unsigned in_flight = 1;
    for (uint32_t i = 0; i < info->swapchainCount; ++i) {
        auto it = wffp::swaps.find(info->pSwapchains[i]);
        if (it == wffp::swaps.end())
            continue;
        auto &s = *it->second;
        if (s.enabled && !q.protected_queue && request && request != s.last_capture &&
            (q.device->families[q.family].queueFlags &
             (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT)) &&
            info->pImageIndices[i] < s.images.size()) {
            pending = true;
            x11_capture |= !s.wayland;
            in_flight = std::max(in_flight, unsigned(s.images.size()));
        }
    }
    bool capture_ready = true;
    if (pending && x11_capture)
        capture_ready = wffp::capture_cursor.prepare(request, in_flight);
    else if (!request)
        wffp::capture_cursor.cancel();
    wffp::RestoreCaptureCursor restore_cursor{
        pending && x11_capture && capture_ready ? &wffp::capture_cursor : nullptr, request};
    for (uint32_t i = 0; i < info->swapchainCount; ++i) {
        auto it = wffp::swaps.find(info->pSwapchains[i]);
        if (it == wffp::swaps.end())
            continue;
        auto &s = *it->second;
        if (!s.wayland)
            wffp::keyboard.poll();
        if (!s.enabled || q.protected_queue ||
            !(q.device->families[q.family].queueFlags &
              (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT)) ||
            info->pImageIndices[i] >= s.images.size())
            continue;
        wffp::update_hud(s);
        const auto &hud = s.hud;
        auto image = s.images[info->pImageIndices[i]];
        bool capture = capture_ready && request && request != s.last_capture;
        // Once any submit consumes the game's waits, subsequent swapchains run on this same queue.
        // Each image has its own present semaphore, reused only after the game reacquires that
        // image.
        auto signal = s.ready[info->pImageIndices[i]];
        bool consumed = false;
        // A resource allocation failure must disable the HUD, not the game. Work that was
        // already submitted has to finish, as this present may no longer wait for it.
        auto disable = [&] {
            s.enabled = false;
            if (consumed) {
                wait_count = 0;
                waits = nullptr;
            }
            try {
                wffp::collect_readback(s, true);
            } catch (const std::exception &e) {
                wffp::log(e.what());
            }
            s.composites.clear();
            s.readback.reset();
        };
        try {
            wffp::collect_readback(s);
            // Samples can wait a frame for the previous one instead of blocking this one.
            bool idle = !s.readback || !s.readback->pending;
            auto now = std::chrono::steady_clock::now();
            // A live relic screen may change selection until countdown completion.
            // Reuse readback without hiding the cursor or triggering OCR again.
            unsigned choice_slots = 0;
            if (idle && request && request == s.last_capture && !hud.pixels.empty() &&
                now >= s.next_choice && now < s.choice_deadline) {
                s.next_choice = now + std::chrono::milliseconds(150);
                uint64_t tracked = 0;
                unsigned slots = 0;
                if (std::ifstream(wffp::pidfile("track")) >> tracked >> slots &&
                    tracked == request && (slots == 3 || slots == 4))
                    choice_slots = slots;
            }
            // EE.log can report the reward screen late, so the CLI also watches for its
            // title. That never competes with a capture it already asked for.
            bool title = false;
            if (idle && !choice_slots && !(request && request != s.last_capture) &&
                now >= s.next_title) {
                uint64_t interval = wffp::read_counter(wffp::file("watch"));
                s.watched = title = interval != 0;
                s.next_title = now + std::chrono::milliseconds(
                                         interval ? std::clamp<uint64_t>(interval, 100, 10000)
                                                  : 1000);
            }
            if (hud.pixels.empty() && !capture && !title) {
                wffp::release_unused(s, image);
                continue;
            }
            wffp::process(s, image, q, queue, wait_count, waits, signal,
                          hud, capture || choice_slots || title, request,
                          VK_IMAGE_LAYOUT_PRESENT_SRC_KHR, &consumed, choice_slots, title);
            wait_count = 0;
            waits = nullptr;
            signals.push_back(signal);
            if (capture) {
                s.last_capture = request;
                s.next_choice = now;
                s.choice_deadline = now + std::chrono::seconds(20);
            }
        } catch (const wffp::VulkanError &e) {
            wffp::log(e.what());
            if (e.result == VK_ERROR_DEVICE_LOST)
                return e.result;
            disable();
        } catch (const std::exception &e) {
            wffp::log(e.what());
            disable();
        }
    }
    restore_cursor.restore();
    if (!signals.empty()) {
        copy.waitSemaphoreCount = signals.size();
        copy.pWaitSemaphores = signals.data();
    } else {
        copy.waitSemaphoreCount = wait_count;
        copy.pWaitSemaphores = waits;
    }
    guard.unlock();
    return q.device->QueuePresentKHR(queue, &copy);
}
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL wffpGetDeviceProcAddr(VkDevice device, const char *name) {
#define HOOK(n)                                                                                    \
    if (!std::strcmp(name, "vk" #n))                                                               \
        return reinterpret_cast<PFN_vkVoidFunction>(wffp##n);
    HOOK(GetDeviceProcAddr)
    HOOK(DestroyDevice) HOOK(GetDeviceQueue) HOOK(GetDeviceQueue2) HOOK(CreateSwapchainKHR)
        HOOK(DestroySwapchainKHR) HOOK(QueuePresentKHR)
#undef HOOK
            std::shared_ptr<wffp::Device>
                d;
    {
        std::lock_guard guard(wffp::mutex);
        auto it = wffp::devices.find(device);
        if (it == wffp::devices.end())
            return nullptr;
        d = it->second;
    }
    return d->gdpa(device, name);
}
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL wffpGetInstanceProcAddr(VkInstance instance,
                                                                 const char *name) {
#define HOOK(n)                                                                                    \
    if (!std::strcmp(name, "vk" #n))                                                               \
        return reinterpret_cast<PFN_vkVoidFunction>(wffp##n);
    HOOK(CreateWaylandSurfaceKHR)
    HOOK(DestroySurfaceKHR) HOOK(GetInstanceProcAddr) HOOK(GetDeviceProcAddr) HOOK(CreateInstance)
        HOOK(DestroyInstance) HOOK(CreateDevice) HOOK(DestroyDevice) HOOK(GetDeviceQueue)
            HOOK(GetDeviceQueue2) HOOK(CreateSwapchainKHR) HOOK(DestroySwapchainKHR)
                HOOK(QueuePresentKHR)
#undef HOOK
                    if (!instance) return nullptr;
    std::shared_ptr<wffp::Instance> i;
    {
        std::lock_guard guard(wffp::mutex);
        auto it = wffp::instances.find(wffp::dispatch_key(instance));
        if (it == wffp::instances.end())
            return nullptr;
        i = it->second;
    }
    return i->gipa(instance, name);
}
VKAPI_ATTR VkResult VKAPI_CALL
vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface *info) {
    if (!info || info->loaderLayerInterfaceVersion < 2)
        return VK_ERROR_INITIALIZATION_FAILED;
    info->loaderLayerInterfaceVersion = 2;
    info->pfnGetInstanceProcAddr = wffpGetInstanceProcAddr;
    info->pfnGetDeviceProcAddr = wffpGetDeviceProcAddr;
    info->pfnGetPhysicalDeviceProcAddr = nullptr;
    return VK_SUCCESS;
}
}

// End-to-end loader/WSI integration, using VK_EXT_headless_surface only.
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <unistd.h>
#include <vector>
#include <vulkan/vulkan.h>
static unsigned errors = 0;
static VKAPI_ATTR VkBool32 VKAPI_CALL validation(VkDebugUtilsMessageSeverityFlagBitsEXT severity,
                                                 VkDebugUtilsMessageTypeFlagsEXT,
                                                 const VkDebugUtilsMessengerCallbackDataEXT *data,
                                                 void *) {
    if (severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT) {
        ++errors;
        std::cerr << data->pMessage << "\n";
    }
    return VK_FALSE;
}
static void check(VkResult r) {
    if (r != VK_SUCCESS)
        throw std::runtime_error("Vulkan error " + std::to_string(r));
}
static void expect(bool yes, const char *message) {
    if (!yes)
        throw std::runtime_error(message);
}
int main() try {
    unsetenv("DISPLAY");
    unsetenv("WAYLAND_DISPLAY");
    setenv("WFFP_GAME_SHORTCUT", "none", 1);
    char temp[] = "/tmp/wffp-present-XXXXXX";
    expect(mkdtemp(temp), "temp dir");
    setenv("WFFP_SESSION", temp, 1);
    const char *extensions[] = {VK_KHR_SURFACE_EXTENSION_NAME,
                                VK_EXT_HEADLESS_SURFACE_EXTENSION_NAME,
                                VK_EXT_DEBUG_UTILS_EXTENSION_NAME};
    const char *layers[] = {"VK_LAYER_KHRONOS_validation", "VK_LAYER_WFFP_hud"};
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.apiVersion = VK_API_VERSION_1_1;
    VkDebugUtilsMessengerCreateInfoEXT debug{
        VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT};
    debug.messageSeverity = VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT;
    debug.messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT |
                        VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT;
    debug.pfnUserCallback = validation;
    VkInstanceCreateInfo ci{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ci.pApplicationInfo = &app;
    ci.enabledExtensionCount = 3;
    ci.ppEnabledExtensionNames = extensions;
    ci.enabledLayerCount = 2;
    ci.ppEnabledLayerNames = layers;
    ci.pNext = &debug;
    VkInstance instance;
    auto result = vkCreateInstance(&ci, nullptr, &instance);
    if (result == VK_ERROR_EXTENSION_NOT_PRESENT) {
        std::cout << "Headless WSI unavailable; offscreen transfer tests still apply.\n";
        return 77;
    }
    check(result);
    VkDebugUtilsMessengerEXT messenger;
    check(reinterpret_cast<PFN_vkCreateDebugUtilsMessengerEXT>(vkGetInstanceProcAddr(
        instance, "vkCreateDebugUtilsMessengerEXT"))(instance, &debug, nullptr, &messenger));
    VkHeadlessSurfaceCreateInfoEXT hi{VK_STRUCTURE_TYPE_HEADLESS_SURFACE_CREATE_INFO_EXT};
    VkSurfaceKHR surface;
    check(reinterpret_cast<PFN_vkCreateHeadlessSurfaceEXT>(vkGetInstanceProcAddr(
        instance, "vkCreateHeadlessSurfaceEXT"))(instance, &hi, nullptr, &surface));
    uint32_t count = 0;
    check(vkEnumeratePhysicalDevices(instance, &count, nullptr));
    expect(count, "no device");
    std::vector<VkPhysicalDevice> ps(count);
    check(vkEnumeratePhysicalDevices(instance, &count, ps.data()));
    auto physical = ps[0];
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &count, nullptr);
    std::vector<VkQueueFamilyProperties> props(count);
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &count, props.data());
    uint32_t family = 0;
    for (; family < count; ++family) {
        VkBool32 support;
        check(vkGetPhysicalDeviceSurfaceSupportKHR(physical, family, surface, &support));
        if (support && (props[family].queueFlags & VK_QUEUE_GRAPHICS_BIT))
            break;
    }
    if (family == count) {
        std::cout << "No headless present queue\n";
        return 77;
    }
    float priority = 1;
    VkDeviceQueueCreateInfo qi{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qi.queueFamilyIndex = family;
    qi.queueCount = 1;
    qi.pQueuePriorities = &priority;
    const char *swap_ext = VK_KHR_SWAPCHAIN_EXTENSION_NAME;
    VkDeviceCreateInfo di{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    di.queueCreateInfoCount = 1;
    di.pQueueCreateInfos = &qi;
    di.enabledExtensionCount = 1;
    di.ppEnabledExtensionNames = &swap_ext;
    VkDevice device;
    check(vkCreateDevice(physical, &di, nullptr, &device));
    VkQueue queue;
    // Exercise both queue retrieval entry points.
    vkGetDeviceQueue(device, family, 0, &queue);
    VkDeviceQueueInfo2 q2{VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2};
    q2.queueFamilyIndex = family;
    vkGetDeviceQueue2(device, &q2, &queue);
    VkSurfaceCapabilitiesKHR caps;
    check(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physical, surface, &caps));
    check(vkGetPhysicalDeviceSurfaceFormatsKHR(physical, surface, &count, nullptr));
    std::vector<VkSurfaceFormatKHR> formats(count);
    check(vkGetPhysicalDeviceSurfaceFormatsKHR(physical, surface, &count, formats.data()));
    auto selected = std::find_if(formats.begin(), formats.end(), [](auto f) {
        return (f.format == VK_FORMAT_B8G8R8A8_UNORM || f.format == VK_FORMAT_R8G8B8A8_UNORM) &&
               f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    });
    expect(selected != formats.end(), "no SDR surface format");
    VkCommandPoolCreateInfo pi{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pi.queueFamilyIndex = family;
    pi.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    VkCommandPool pool;
    check(vkCreateCommandPool(device, &pi, nullptr, &pool));
    VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    ai.commandPool = pool;
    ai.commandBufferCount = 1;
    ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    VkCommandBuffer cmd;
    check(vkAllocateCommandBuffers(device, &ai, &cmd));
    for (unsigned pass = 0; pass < 2; ++pass) {
        VkExtent2D extent = caps.currentExtent.width == UINT32_MAX
                                ? VkExtent2D{320 + pass * 320, 240 + pass * 240}
                                : caps.currentExtent;
        VkSwapchainCreateInfoKHR si{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
        si.surface = surface;
        si.minImageCount = caps.minImageCount;
        si.imageFormat = selected->format;
        si.imageColorSpace = selected->colorSpace;
        si.imageExtent = extent;
        si.imageArrayLayers = 1;
        si.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT;
        si.preTransform = caps.currentTransform;
        si.compositeAlpha = static_cast<VkCompositeAlphaFlagBitsKHR>(
            caps.supportedCompositeAlpha & (~caps.supportedCompositeAlpha + 1));
        si.presentMode = VK_PRESENT_MODE_FIFO_KHR;
        si.clipped = VK_TRUE;
        VkSwapchainKHR swap;
        check(vkCreateSwapchainKHR(device, &si, nullptr, &swap));
        check(vkGetSwapchainImagesKHR(device, swap, &count, nullptr));
        std::vector<VkImage> images(count);
        check(vkGetSwapchainImagesKHR(device, swap, &count, images.data()));
        auto session = std::filesystem::path(temp);
        std::ofstream(session / "capture") << (pass + 1);
        auto choice = session / ("choice-" + std::to_string(getpid()));
        std::filesystem::remove(choice);
        auto captured = session / ("frame-" + std::to_string(getpid()));
        std::filesystem::remove(captured);
        std::ofstream(session / ("track-" + std::to_string(getpid()))) << (pass + 1) << " 4";
        for (unsigned frame = 0; frame < 4; ++frame) {
            VkSemaphoreCreateInfo seminfo{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
            VkSemaphore acquired, rendered;
            check(vkCreateSemaphore(device, &seminfo, nullptr, &acquired));
            check(vkCreateSemaphore(device, &seminfo, nullptr, &rendered));
            uint32_t index;
            check(
                vkAcquireNextImageKHR(device, swap, UINT64_MAX, acquired, VK_NULL_HANDLE, &index));
            check(vkResetCommandBuffer(cmd, 0));
            VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
            check(vkBeginCommandBuffer(cmd, &bi));
            VkImageMemoryBarrier barrier{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
            barrier.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
            barrier.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            barrier.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            barrier.srcQueueFamilyIndex = barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            barrier.image = images[index];
            barrier.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                                 VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, nullptr, 0, nullptr, 1,
                                 &barrier);
            VkClearColorValue color{{.25f, .5f, .75f, 1.f}};
            vkCmdClearColorImage(cmd, images[index], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &color,
                                 1, &barrier.subresourceRange);
            barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            barrier.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
            barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            barrier.dstAccessMask = 0;
            vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT,
                                 VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, nullptr, 0, nullptr, 1,
                                 &barrier);
            check(vkEndCommandBuffer(cmd));
            VkPipelineStageFlags stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
            VkSubmitInfo submit{VK_STRUCTURE_TYPE_SUBMIT_INFO};
            submit.waitSemaphoreCount = 1;
            submit.pWaitSemaphores = &acquired;
            submit.pWaitDstStageMask = &stage;
            submit.commandBufferCount = 1;
            submit.pCommandBuffers = &cmd;
            submit.signalSemaphoreCount = 1;
            submit.pSignalSemaphores = &rendered;
            check(vkQueueSubmit(queue, 1, &submit, VK_NULL_HANDLE));
            VkPresentInfoKHR present{VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
            present.waitSemaphoreCount = 1;
            present.pWaitSemaphores = &rendered;
            present.swapchainCount = 1;
            present.pSwapchains = &swap;
            present.pImageIndices = &index;
            check(vkQueuePresentKHR(queue, &present));
            check(vkQueueWaitIdle(queue));
            vkDestroySemaphore(device, acquired, nullptr);
            vkDestroySemaphore(device, rendered, nullptr);
            // Each capture is handed over by the present after it, without stalling its own.
            if (frame >= 1) {
                auto capture_size = std::filesystem::file_size(captured);
                expect(capture_size >= 24 &&
                           capture_size < uint64_t(extent.width) * extent.height * 4 / 10,
                       "layer did not capture via present");
                if (frame >= 2)
                    expect(std::filesystem::file_size(choice) < capture_size,
                           "missing compact relic choice capture during HUD presentation");
            }
            // Enable a visible HUD for subsequent presents, testing hook semaphore reuse.
            std::vector<uint8_t> hud{'W', 'F', 'H', '1'};
            for (uint32_t value : {8u, 8u, 32u, 16u, extent.width, extent.height})
                for (int i = 0; i < 4; ++i)
                    hud.push_back(value >> (8 * i));
            hud.resize(28 + 32 * 16 * 4, 255);
            std::ofstream out(session / ("hud-" + std::to_string(getpid())), std::ios::binary);
            out.write(reinterpret_cast<char *>(hud.data()), hud.size());
        }
        check(vkDeviceWaitIdle(device));
        vkDestroySwapchainKHR(device, swap, nullptr);
    }
    vkDestroyCommandPool(device, pool, nullptr);
    vkDestroyDevice(device, nullptr);
    vkDestroySurfaceKHR(instance, surface, nullptr);
    reinterpret_cast<PFN_vkDestroyDebugUtilsMessengerEXT>(vkGetInstanceProcAddr(
        instance, "vkDestroyDebugUtilsMessengerEXT"))(instance, messenger, nullptr);
    vkDestroyInstance(instance, nullptr);
    std::filesystem::remove_all(temp);
    expect(errors == 0, "validation errors");
    std::cout
        << "Headless loader, swapchain, capture, HUD, resize, and present integration passed.\n";
} catch (const std::exception &e) {
    std::cerr << e.what() << "\n";
    return 1;
}

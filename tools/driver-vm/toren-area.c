// SPDX-License-Identifier: MIT OR GPL-2.0
/*
 * /dev/toren-area: a dma-buf for memory that Toren shows this guest while it runs (ADR-0071, docs/DRIVER_VM.md). Linux
 * does not know of that memory: it is no RAM of the guest's, and it is gone when Toren takes it back. The renderer
 * maps the descriptor, or gives it to the graphics driver, which lets the card reach the memory.
 *
 * Reading the device answers with the number of an area that nobody has any more: no descriptor, no mapping, no import and
 * no work of the card's. Until then its addresses must not be used for something else.
 */
#include <linux/dma-buf.h>
#include <linux/dma-mapping.h>
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/ioport.h>
#include <linux/kref.h>
#include <linux/list.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/poll.h>
#include <linux/scatterlist.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/wait.h>

/* Where Toren's `vm_map` can put memory. */
#define FIRST (1ULL << 32)
#define END (1ULL << 38)
/* One entry for the card: a power of two that an `unsigned int` can hold. */
#define PIECE (1ULL << 30)

struct toren_area {
	__u64 start;
	__u64 size;
	/* The caller's name for it. */
	__u64 number;
};

/* Answers with a descriptor. */
#define TOREN_AREA_OPEN _IOW('T', 0xa0, struct toren_area)

/* One opening of the device. */
struct opened {
	struct kref count;
	spinlock_t lock;
	struct list_head gone;
	wait_queue_head_t wait;
};

struct area {
	struct toren_area at;
	struct opened *opened;
	struct list_head gone;
};

static void free_opened(struct kref *count)
{
	struct opened *opened = container_of(count, struct opened, count);
	struct area *area, *next;

	list_for_each_entry_safe(area, next, &opened->gone, gone)
		kfree(area);
	kfree(opened);
}

static void unmap(struct device *dev, struct sg_table *table, enum dma_data_direction way)
{
	struct scatterlist *sg;
	unsigned int i;

	for_each_sgtable_dma_sg(table, sg, i)
		if (sg_dma_len(sg))
			dma_unmap_resource(dev, sg_dma_address(sg), sg_dma_len(sg), way, 0);
	sg_free_table(table);
	kfree(table);
}

static struct sg_table *area_map(struct dma_buf_attachment *at, enum dma_data_direction way)
{
	struct toren_area *area = &((struct area *)at->dmabuf->priv)->at;
	struct sg_table *table;
	struct scatterlist *sg;
	unsigned int i;
	int error;

	table = kzalloc(sizeof(*table), GFP_KERNEL);
	if (!table)
		return ERR_PTR(-ENOMEM);
	error = sg_alloc_table(table, DIV_ROUND_UP_ULL(area->size, PIECE), GFP_KERNEL);
	if (error) {
		kfree(table);
		return ERR_PTR(error);
	}
	/* There is no `struct page` behind it: only the addresses for the card are set. */
	for_each_sgtable_dma_sg(table, sg, i) {
		u64 offset = i * PIECE;
		size_t size = min(area->size - offset, PIECE);
		dma_addr_t address = dma_map_resource(at->dev, area->start + offset, size, way, 0);

		if (dma_mapping_error(at->dev, address)) {
			unmap(at->dev, table, way);
			return ERR_PTR(-EIO);
		}
		sg_dma_address(sg) = address;
		sg_dma_len(sg) = size;
	}
	return table;
}

static void area_unmap(struct dma_buf_attachment *at, struct sg_table *table, enum dma_data_direction way)
{
	unmap(at->dev, table, way);
}

/* Ordinary cached memory, as in the program that shares it. */
static int area_mmap(struct dma_buf *buffer, struct vm_area_struct *vma)
{
	struct toren_area *area = &((struct area *)buffer->priv)->at;

	/* dma_buf_mmap has checked that it lies within the buffer. */
	return remap_pfn_range(vma, vma->vm_start, (area->start >> PAGE_SHIFT) + vma->vm_pgoff,
			       vma->vm_end - vma->vm_start, vma->vm_page_prot);
}

static void area_release(struct dma_buf *buffer)
{
	struct area *area = buffer->priv;
	struct opened *opened = area->opened;

	spin_lock(&opened->lock);
	list_add_tail(&area->gone, &opened->gone);
	spin_unlock(&opened->lock);
	wake_up_interruptible(&opened->wait);
	kref_put(&opened->count, free_opened);
}

static const struct dma_buf_ops area_ops = {
	.map_dma_buf = area_map,
	.unmap_dma_buf = area_unmap,
	.mmap = area_mmap,
	.release = area_release,
};

static long device_ioctl(struct file *file, unsigned int request, unsigned long argument)
{
	struct opened *opened = file->private_data;
	DEFINE_DMA_BUF_EXPORT_INFO(info);
	struct dma_buf *buffer;
	struct toren_area *at;
	struct area *area;
	int fd;

	if (request != TOREN_AREA_OPEN)
		return -ENOTTY;
	area = kzalloc(sizeof(*area), GFP_KERNEL);
	if (!area)
		return -ENOMEM;
	at = &area->at;
	fd = -EFAULT;
	if (copy_from_user(at, (void __user *)argument, sizeof(*at)))
		goto free;
	fd = -EINVAL;
	if (!at->size || !PAGE_ALIGNED(at->start | at->size) || at->start < FIRST || at->start >= END ||
	    at->size > END - at->start ||
	    region_intersects(at->start, at->size, IORESOURCE_SYSTEM_RAM, IORES_DESC_NONE) != REGION_DISJOINT)
		goto free;
	/* First the number of the descriptor: once there is a buffer, a failure would tell of an area that never was. */
	fd = get_unused_fd_flags(O_CLOEXEC);
	if (fd < 0)
		goto free;
	area->opened = opened;
	info.ops = &area_ops;
	info.size = at->size;
	info.flags = O_RDWR | O_CLOEXEC;
	info.priv = area;
	buffer = dma_buf_export(&info);
	if (IS_ERR(buffer)) {
		put_unused_fd(fd);
		fd = PTR_ERR(buffer);
		goto free;
	}
	kref_get(&opened->count);
	fd_install(fd, buffer->file);
	return fd;
free:
	kfree(area);
	return fd;
}

static ssize_t device_read(struct file *file, char __user *to, size_t size, loff_t *offset)
{
	struct opened *opened = file->private_data;
	struct area *area;
	u64 number;

	if (size < sizeof(number))
		return -EINVAL;
	spin_lock(&opened->lock);
	area = list_first_entry_or_null(&opened->gone, struct area, gone);
	if (area)
		list_del(&area->gone);
	spin_unlock(&opened->lock);
	if (!area)
		return -EAGAIN;
	number = area->at.number;
	kfree(area);
	return copy_to_user(to, &number, sizeof(number)) ? -EFAULT : sizeof(number);
}

static __poll_t device_poll(struct file *file, struct poll_table_struct *table)
{
	struct opened *opened = file->private_data;

	poll_wait(file, &opened->wait, table);
	return list_empty_careful(&opened->gone) ? 0 : EPOLLIN | EPOLLRDNORM;
}

static int device_open(struct inode *inode, struct file *file)
{
	struct opened *opened = kzalloc(sizeof(*opened), GFP_KERNEL);

	if (!opened)
		return -ENOMEM;
	kref_init(&opened->count);
	spin_lock_init(&opened->lock);
	INIT_LIST_HEAD(&opened->gone);
	init_waitqueue_head(&opened->wait);
	file->private_data = opened;
	return 0;
}

static int device_release(struct inode *inode, struct file *file)
{
	struct opened *opened = file->private_data;

	kref_put(&opened->count, free_opened);
	return 0;
}

static const struct file_operations device_operations = {
	.owner = THIS_MODULE,
	.open = device_open,
	.release = device_release,
	.read = device_read,
	.poll = device_poll,
	.unlocked_ioctl = device_ioctl,
};

static struct miscdevice device = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "toren-area",
	.fops = &device_operations,
	.mode = 0600,
};
builtin_misc_device(device);
MODULE_IMPORT_NS("DMA_BUF");

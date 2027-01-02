-- Who asks for a photo may only see it if its post wasn't removed. Without this,
-- every photo reads all posts.
CREATE INDEX posts_image ON posts (image) WHERE image IS NOT NULL;

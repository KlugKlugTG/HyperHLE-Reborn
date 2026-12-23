precision highp int;
//EntryPoint avatarVS
#define avatarVS main
#define LIGHTING 1
#define LIGHTMAPPING 1
#define SILHOUETTE 0
#define VERTEX_BLENDING 1
#define MIPBIAS 0
// Avatar Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;

#if !SILHOUETTE
uniform mat2 _texMatrix;// : ig_matrix_texture;
#endif

#if VERTEX_BLENDING
uniform vec4 _bones[120];// : ig_matrix_blending;
#endif

#if LIGHTING && !SILHOUETTE
#if LIGHTMAPPING
uniform mat3 _normalMatrix;// : ig_matrix_modelview;
#else
uniform vec4 _lightDirectionKey;// : gh_light_direction_key;
uniform vec4 _lightDirectionRim;// : gh_light_direction_rim;
uniform vec4 _lightColorKey;// : gh_light_color_key;
uniform vec4 _lightColorRim;// : gh_light_color_rim;
uniform vec4 _lightColorAmbient;// : gh_light_color_ambient;
#endif
#endif

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

attribute vec4 ig_vertex_position;
#if !SILHOUETTE
attribute vec2 ig_vertex_texcoord;
#endif
#if VERTEX_BLENDING
attribute vec4 ig_vertex_weight;
attribute vec4 ig_vertex_index;
#endif
#if LIGHTING && !SILHOUETTE
attribute vec3 ig_vertex_normal;
#endif

#if !SILHOUETTE
varying vec2 v_DiffuseTexCoord;
#if LIGHTING
#if LIGHTMAPPING
varying vec2 v_LightmapTexCoord;
#else
varying highp vec4 v_Color;
#endif
#endif
#endif

///////////////////////////////////////////////
// Vertex Shader
///////////////////////////////////////////////

void main()
{
#if VERTEX_BLENDING

	// Vertex blending -- 3 weights per bone.
	vec4 pos = vec4(0, 0, 0, 1);
#if LIGHTING && !SILHOUETTE
	vec3 normal = vec3(0, 0, 0);
#endif

	for (int i = 0; i < 3; ++i)
	{
		float curWeight = ig_vertex_weight[i];
		int curIndex = int(ig_vertex_index[i]) * 3;

		pos.x += dot(_bones[curIndex + 0], ig_vertex_position) * curWeight;
		pos.y += dot(_bones[curIndex + 1], ig_vertex_position) * curWeight;
		pos.z += dot(_bones[curIndex + 2], ig_vertex_position) * curWeight;

#if LIGHTING && !SILHOUETTE
		normal.x += dot(_bones[curIndex + 0].xyz, ig_vertex_normal) * curWeight;
		normal.y += dot(_bones[curIndex + 1].xyz, ig_vertex_normal) * curWeight;
		normal.z += dot(_bones[curIndex + 2].xyz, ig_vertex_normal) * curWeight;
#endif
	}

#else

	// Static geometry.
	vec4 pos = ig_vertex_position;
#if LIGHTING && !SILHOUETTE
	vec3 normal = ig_vertex_normal;
#endif

#endif

	gl_Position = _mvpMatrix * pos;
	
#if !SILHOUETTE
	v_DiffuseTexCoord = _texMatrix * ig_vertex_texcoord;
	
#if LIGHTING
#if LIGHTMAPPING
	normal = _normalMatrix * normal;
	v_LightmapTexCoord = (normal.xy * vec2(0.5, 0.5)) + vec2(0.5, 0.5);
#else
	// Lighting -- 1 diffuse, 1 spec, 1 ambient.
	vec4 key = _lightColorKey * clamp(dot(_lightDirectionKey.xyz, normal), 0.0, 1.0);

	vec3 halfVector = normalize(_lightDirectionRim.xyz + normalize(pos.xyz));
	// XXX specular power of 1.0 looks good for our rim light.  So no pow() necessary.
	vec4 rim = _lightColorRim * clamp(dot(normal, halfVector), 0.0, 1.0);

	v_Color = _lightColorAmbient + key + rim;
#endif
#endif
#endif
}
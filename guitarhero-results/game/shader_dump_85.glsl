precision highp int;
//EntryPoint dynamiclightmapPS
#define dynamiclightmapPS main
// Dynamic Lightmap Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

uniform vec4 _lightColorKey;// : gh_light_color_key;
uniform vec4 _lightColorRim;// : gh_light_color_rim;
uniform vec4 _lightColorAmbient;// : gh_light_color_ambient;

uniform vec4 _lightColorFill[6];// : gh_light_color_fill;

uniform float _lightCoeffIrradiance[6];// : gh_light_coeff_irradiance;
uniform vec4 _lightColorIrradiance[6];// : gh_light_color_irradiance;

uniform highp sampler2D _normalMap;
uniform highp sampler2D _packedIrradianceMapA;
uniform highp sampler2D _packedIrradianceMapB;

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

varying vec2 v_TexCoord;
varying vec3 v_LightVecKey;
varying vec3 v_LightVecFill0;
varying vec3 v_LightVecFill1;
varying vec3 v_LightVecFill2;
varying vec3 v_LightVecFill3;
varying vec3 v_LightVecFill4;
varying vec3 v_LightVecFill5;

///////////////////////////////////////////////
// Pixel Shader
///////////////////////////////////////////////

void main()
{
	vec4 normal = texture2D(_normalMap, v_TexCoord);
	vec4 irradianceA = texture2D(_packedIrradianceMapA, v_TexCoord);
	vec4 irradianceB = texture2D(_packedIrradianceMapB, v_TexCoord);

	vec4 key = _lightColorKey * clamp(dot(v_LightVecKey, normal.xyz), 0.0, 1.0);
	vec4 rim = _lightColorRim * irradianceA.x;

	vec4 fill0 = _lightColorFill[0] * clamp(dot(v_LightVecFill0, normal.xyz), 0.0, 1.0);
	vec4 fill1 = _lightColorFill[1] * clamp(dot(v_LightVecFill1, normal.xyz), 0.0, 1.0);
	vec4 fill2 = _lightColorFill[2] * clamp(dot(v_LightVecFill2, normal.xyz), 0.0, 1.0);
	vec4 fill3 = _lightColorFill[3] * clamp(dot(v_LightVecFill3, normal.xyz), 0.0, 1.0);
	vec4 fill4 = _lightColorFill[4] * clamp(dot(v_LightVecFill4, normal.xyz), 0.0, 1.0);
	vec4 fill5 = _lightColorFill[5] * clamp(dot(v_LightVecFill5, normal.xyz), 0.0, 1.0);
	
	vec4 irradiance0 = _lightColorIrradiance[0] * _lightCoeffIrradiance[0] * irradianceA.y;
	vec4 irradiance1 = _lightColorIrradiance[1] * _lightCoeffIrradiance[1] * irradianceA.z;
	vec4 irradiance2 = _lightColorIrradiance[2] * _lightCoeffIrradiance[2] * irradianceA.w;
	vec4 irradiance3 = _lightColorIrradiance[3] * _lightCoeffIrradiance[3] * irradianceB.x;
	vec4 irradiance4 = _lightColorIrradiance[4] * _lightCoeffIrradiance[4] * irradianceB.y;
	vec4 irradiance5 = _lightColorIrradiance[5] * _lightCoeffIrradiance[5] * irradianceB.z;

	gl_FragColor = _lightColorAmbient + key + rim +
		fill0 + fill1 + fill2 + fill3 + fill4 + fill5 + 
		irradiance0 + irradiance1 + irradiance2 + irradiance3 + irradiance4 + irradiance5;
}